//! Typed hook results, matchers, and ordered hook chains.
//!
//! This module is the single authority for interpreting a hook command's
//! result (exit code plus optional JSON on stdout) and for composing several
//! hooks that subscribe to the same event:
//!
//! * hooks run in configured order;
//! * any `deny` wins immediately and discards earlier mutations;
//! * `ask` outranks `allow`;
//! * `updatedInput` mutations compose in order (each hook sees the previous
//!   hook's output);
//! * a `PreToolUse` timeout, signal kill, invalid configuration, or malformed
//!   decision fails closed (deny).

use crate::agent_hooks::bus::ProcessLaunchAdapter;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

/// Default per-hook timeout.
pub const DEFAULT_HOOK_TIMEOUT: Duration = Duration::from_secs(30);
/// Upper bound accepted from configuration.
pub const MAX_HOOK_TIMEOUT_SECS: u64 = 600;
/// Env var holding the multi-hook configuration JSON (the JSON form of rule 58). The other
/// two surfaces are the `[hooks]` config key and the project hook file; there is no per-event
/// environment variable.
pub const HOOKS_JSON_ENV: &str = "RIGHTKIT_HOOKS_JSON";

/// Project hook file, relative to the workspace root. Read only in a trusted workspace (rules 13
/// and 58).
pub const PROJECT_HOOK_FILE: &str = ".rightkit/hooks.json";

/// The project hook file path under the host's state folder (`<state dir>/hooks.json`).
pub fn project_hook_file() -> String {
    format!("{}/hooks.json", crate::agent_hooks::state_dir_name())
}

/// Every event name in the supported taxonomy (rule 58, parity list Q44): Claude Code's events
/// including the permission-request and tool-failure events, and the Codex events this crate
/// lacked (`PreModelRequest`, `PostModelRequest`, `PostCompact`, `SubagentStart`, `Interrupt`).
/// The first nine are the events published on the bus as `HookEvent` variants, in that order.
/// The rest are fired through the chain; `PreCommit`, the auditor gate, also has a variant.
pub const HOOK_EVENT_NAMES: &[&str] = &[
    "PreToolUse",
    "PostToolUse",
    "UserPromptSubmit",
    "Stop",
    "SubagentStop",
    "SessionStart",
    "SessionEnd",
    "PreCompact",
    "Notification",
    "PostToolUseFailure",
    "PermissionRequest",
    "PreModelRequest",
    "PostModelRequest",
    "PostCompact",
    "SubagentStart",
    "Interrupt",
    "PostToolBatch",
    "PermissionDenied",
    "PreModelSwitch",
    "PostModelSwitch",
    "DirectoryAdded",
    "FileChanged",
    "PreCommit",
];

/// Whether a timeout on `event` must be treated as a deny.
pub fn fails_closed(event: &str) -> bool {
    event == "PreToolUse"
}

/// Bytes of each hook stream the launchers keep (`HOOK_STREAM_CAPTURE_LIMIT` in `bus.rs` and in the
/// daemon's launcher, both 256 KiB). Stdout this long was cut, so it is not the hook's whole answer.
const HOOK_STDOUT_CAPTURE_LIMIT: usize = 256 * 1024;

/// Exit-0 stdout cut at the capture limit that opens a JSON object but does not parse, for example a
/// `{"decision":"deny",...}` truncated mid-document. A fail-closed event must not read it as "no
/// decision" (allow). Shorter stdout that does not parse is not truncated; [`parse_result_json`]
/// handles it (first JSON value, restrictive fields only).
fn is_truncated_json_object(stdout: &[u8]) -> bool {
    if stdout.len() < HOOK_STDOUT_CAPTURE_LIMIT {
        return false;
    }
    let text = String::from_utf8_lossy(stdout);
    let text = text.trim();
    text.starts_with('{') && serde_json::from_str::<Value>(text).is_err()
}

/// A permission decision expressed by a hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookDecision {
    Allow,
    Ask,
    Deny,
    /// `{"decision": "defer"}`: the hook does not decide now. The call does not run on this
    /// answer: an attended session asks the operator (as for `ask`), an unattended one denies it
    /// at once through the engine's unattended denial, and the model is told the call was
    /// deferred with the hook's reason. The chain reports it as an `ask` whose reason starts
    /// `deferred by <event> hook`.
    Defer,
}

/// Typed JSON result of a hook:
/// `{decision, reason, updatedInput, additionalContext, continue, stopReason}`.
#[derive(Debug, Clone, PartialEq)]
pub struct HookResult {
    pub decision: Option<HookDecision>,
    pub reason: Option<String>,
    pub updated_input: Option<Value>,
    pub additional_context: Option<String>,
    /// A `PostToolUse` hook that declares `"rewrite": true` may replace the tool's result text.
    pub updated_output: Option<String>,
    pub continue_: bool,
    pub stop_reason: Option<String>,
}

impl Default for HookResult {
    fn default() -> Self {
        Self {
            decision: None,
            reason: None,
            updated_input: None,
            additional_context: None,
            updated_output: None,
            continue_: true,
            stop_reason: None,
        }
    }
}

/// Interpretation of one hook process outcome.
#[derive(Debug, Clone, PartialEq)]
pub enum ParsedHook {
    Result(HookResult),
    /// Non-blocking failure (exit 1 or any other non-zero, non-2 code).
    Error(String),
    /// Killed by a signal: no exit evidence.
    Terminated(String),
}

fn first_non_empty<'a>(candidates: &[&'a str]) -> Option<&'a str> {
    candidates.iter().copied().find(|text| !text.is_empty())
}

/// Interpret exit code + stdout + stderr.
///
/// * `0` — success; stdout is parsed as a typed JSON result when it is a JSON
///   object; stdout that only starts with one keeps the deny/ask/stop of its
///   first JSON value; anything else is ignored.
/// * `2` — block; stderr (falling back to stdout) is the reason.
/// * other — non-blocking error.
pub fn parse_hook_output(
    code: Option<i32>,
    stdout: &str,
    stderr: &str,
    default_deny: &str,
    default_error: &str,
) -> ParsedHook {
    let out = stdout.trim();
    let err = stderr.trim();
    match code {
        None => ParsedHook::Terminated(match first_non_empty(&[err]) {
            Some(text) => format!("hook terminated by signal: {text}"),
            None => "hook terminated by signal".to_string(),
        }),
        Some(2) => ParsedHook::Result(HookResult {
            decision: Some(HookDecision::Deny),
            reason: Some(
                first_non_empty(&[err, out])
                    .unwrap_or(default_deny)
                    .to_string(),
            ),
            ..HookResult::default()
        }),
        Some(0) => ParsedHook::Result(parse_result_json(out)),
        Some(1) => ParsedHook::Error(
            first_non_empty(&[err, out])
                .unwrap_or(default_error)
                .to_string(),
        ),
        Some(other) => ParsedHook::Error(format!(
            "hook exited with unexpected code {other}: {}",
            first_non_empty(&[err, out]).unwrap_or("")
        )),
    }
}

fn parse_result_json(stdout: &str) -> HookResult {
    if !stdout.starts_with('{') {
        return HookResult::default();
    }
    match serde_json::from_str::<Value>(stdout) {
        Ok(Value::Object(map)) => result_from_map(&map),
        Ok(_) => HookResult::default(),
        Err(_) => restrictive_prefix_result(stdout),
    }
}

/// Stdout that is not exactly one JSON document (a JSON object followed by a stray log line, two
/// objects, prose that starts with `{`). The first complete JSON value is read, and only what can
/// stop the tool is honoured: a deny, an ask, an unrecognised decision (deny) or `continue: false`.
/// An allow, `updatedInput` and `additionalContext` from such output are ignored, so ambiguous
/// output never widens authority; with nothing restrictive in it, the result is "no decision", as
/// before.
fn restrictive_prefix_result(stdout: &str) -> HookResult {
    let Some(Ok(Value::Object(map))) = serde_json::Deserializer::from_str(stdout)
        .into_iter::<Value>()
        .next()
    else {
        return HookResult::default();
    };
    let parsed = result_from_map(&map);
    let mut result = HookResult::default();
    if matches!(
        parsed.decision,
        Some(HookDecision::Deny) | Some(HookDecision::Ask) | Some(HookDecision::Defer)
    ) {
        result.decision = parsed.decision;
        result.reason = parsed.reason.clone();
    }
    if !parsed.continue_ {
        result.continue_ = false;
        result.stop_reason = parsed.stop_reason;
        if result.reason.is_none() {
            result.reason = parsed.reason;
        }
    }
    result
}

fn result_from_map(map: &serde_json::Map<String, Value>) -> HookResult {
    let specific = map.get("hookSpecificOutput").and_then(Value::as_object);
    let is_allow = |value: &Value| {
        value.as_str().is_some_and(|text| {
            text.eq_ignore_ascii_case("allow") || text.eq_ignore_ascii_case("approve")
        })
    };
    let lookup = |top: &str, nested: &str| -> Option<&Value> {
        map.get(top)
            .or_else(|| specific.and_then(|s| s.get(nested)))
    };
    let mut result = HookResult::default();

    // Versioned legacy transform envelope.
    if map.get("schemaVersion") == Some(&serde_json::json!(1))
        && map.get("action").and_then(Value::as_str) == Some("transform")
    {
        if let Some(arguments) = map.get("arguments") {
            result.updated_input = Some(arguments.clone());
        }
    }

    // A top-level allow (Claude Code's deprecated form) never outranks the event-specific answer.
    let nested = specific.and_then(|s| s.get("permissionDecision"));
    let decision = match (map.get("decision"), nested) {
        (Some(top), Some(nested)) if is_allow(top) => Some(nested),
        (top, nested) => top.or(nested),
    };
    if let Some(decision) = decision {
        result.decision = Some(
            match decision.as_str().map(str::to_ascii_lowercase).as_deref() {
                Some("allow") | Some("approve") => HookDecision::Allow,
                Some("ask") => HookDecision::Ask,
                Some("defer") => HookDecision::Defer,
                Some("deny") | Some("block") => HookDecision::Deny,
                // A gate that answers with something unintelligible must not
                // silently allow.
                _ => {
                    result.reason =
                        Some(format!("hook returned unrecognized decision: {decision}"));
                    HookDecision::Deny
                }
            },
        );
    }
    if let Some(reason) = lookup("reason", "permissionDecisionReason").and_then(Value::as_str) {
        result.reason = Some(reason.to_string());
    }
    if let Some(updated) = lookup("updatedInput", "updatedInput") {
        result.updated_input = Some(updated.clone());
    }
    if let Some(context) = lookup("additionalContext", "additionalContext").and_then(Value::as_str)
    {
        result.additional_context = Some(context.to_string());
    }
    if let Some(output) = lookup("updatedOutput", "updatedOutput").and_then(Value::as_str) {
        result.updated_output = Some(output.to_string());
    }
    if let Some(false) = map.get("continue").and_then(Value::as_bool) {
        result.continue_ = false;
    }
    if let Some(stop) = map.get("stopReason").and_then(Value::as_str) {
        result.stop_reason = Some(stop.to_string());
    }
    result
}

/// What a configured hook does when its event fires.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HookKind {
    /// A shell command run by the chain; it can allow, ask, deny and mutate.
    #[default]
    Command,
    /// A URL POSTed the event payload by the daemon (fire-and-forget).
    Url,
    /// A qualified MCP tool invoked with the event payload by the daemon (fire-and-forget).
    Mcp,
}

impl HookKind {
    /// The `type` spelling in the configuration.
    pub fn as_str(self) -> &'static str {
        match self {
            HookKind::Command => "command",
            HookKind::Url => "url",
            HookKind::Mcp => "mcp",
        }
    }
}

/// One configured hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookSpec {
    /// Tool-name matcher: absent, empty, or `*` match everything; otherwise a
    /// regex that must match the whole tool name (`Edit|Write`, `mcp__.*`).
    pub matcher: Option<String>,
    /// The command line for [`HookKind::Command`], the URL for [`HookKind::Url`], the qualified
    /// tool name for [`HookKind::Mcp`].
    pub command: String,
    pub timeout: Duration,
    pub kind: HookKind,
    /// A `PostToolUse` command hook that may rewrite the tool result (`"rewrite": true`). The
    /// engine awaits it before the result is stored; every other hook stays fire-and-forget.
    pub rewrite: bool,
    /// `"onFailure": "block"`: a failure of this hook (exit 1 or any other non-zero code that is
    /// not a decision, a start failure, a timeout, a signal kill, an unreadable answer) denies
    /// the event instead of being a non-blocking error. Without it, only a fail-closed event
    /// (`PreToolUse`) denies on those failures.
    pub block_on_failure: bool,
    /// `"stdin": true`: this command hook reads the event JSON on standard input, so tool
    /// arguments too large for the environment are sent there instead of being refused. Every
    /// command hook is sent the JSON when the launcher can deliver it.
    pub stdin: bool,
}

impl HookSpec {
    pub fn new(command: impl Into<String>) -> Self {
        Self {
            matcher: None,
            command: command.into(),
            timeout: DEFAULT_HOOK_TIMEOUT,
            kind: HookKind::Command,
            rewrite: false,
            block_on_failure: false,
            stdin: false,
        }
    }

    pub fn with_stdin_input(mut self) -> Self {
        self.stdin = true;
        self
    }

    pub fn with_block_on_failure(mut self) -> Self {
        self.block_on_failure = true;
        self
    }

    pub fn with_rewrite(mut self) -> Self {
        self.rewrite = true;
        self
    }

    pub fn with_kind(mut self, kind: HookKind) -> Self {
        self.kind = kind;
        self
    }

    pub fn with_matcher(mut self, matcher: impl Into<String>) -> Self {
        self.matcher = Some(matcher.into());
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Whether this hook applies to `target` (a tool name, when the event has
    /// one). Events without a target ignore the matcher. An invalid regex
    /// matches (fails closed: the hook runs rather than being skipped).
    pub fn matches(&self, target: Option<&str>) -> bool {
        let Some(matcher) = self.matcher.as_deref().map(str::trim) else {
            return true;
        };
        if matcher.is_empty() || matcher == "*" {
            return true;
        }
        let Some(target) = target else {
            return true;
        };
        match regex::Regex::new(&format!("^(?:{matcher})$")) {
            Ok(re) => re.is_match(target),
            Err(_) => true,
        }
    }
}

fn spec_from_entry(entry: &Value, inherited_matcher: Option<&str>) -> Result<HookSpec, String> {
    let command = entry
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .ok_or_else(|| "hook entry is missing a non-empty \"command\"".to_string())?;
    let matcher = entry
        .get("matcher")
        .and_then(Value::as_str)
        .or(inherited_matcher)
        .map(str::to_string);
    let timeout = match entry.get("timeoutSecs").or_else(|| entry.get("timeout")) {
        None => DEFAULT_HOOK_TIMEOUT,
        Some(value) => {
            let secs = value
                .as_u64()
                .ok_or_else(|| "hook timeout must be a positive integer".to_string())?;
            Duration::from_secs(secs.clamp(1, MAX_HOOK_TIMEOUT_SECS))
        }
    };
    let kind = match entry.get("type").and_then(Value::as_str) {
        None | Some("command") => HookKind::Command,
        Some("url") => HookKind::Url,
        Some("mcp") => HookKind::Mcp,
        Some(other) => return Err(format!("unknown hook type `{other}` (command, url or mcp)")),
    };
    let rewrite = entry
        .get("rewrite")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if rewrite && kind != HookKind::Command {
        return Err("only a command hook can set \"rewrite\"".to_string());
    }
    let block_on_failure = match entry.get("onFailure") {
        None => false,
        Some(value) => match value.as_str() {
            Some("block") => true,
            Some("continue") => false,
            _ => {
                return Err("hook \"onFailure\" must be \"block\" or \"continue\"".to_string());
            }
        },
    };
    if block_on_failure && kind != HookKind::Command {
        return Err("only a command hook can set \"onFailure\"".to_string());
    }
    let stdin = entry.get("stdin").and_then(Value::as_bool).unwrap_or(false);
    if stdin && kind != HookKind::Command {
        return Err("only a command hook can set \"stdin\"".to_string());
    }
    Ok(HookSpec {
        matcher,
        command: command.to_string(),
        timeout,
        kind,
        rewrite,
        block_on_failure,
        stdin,
    })
}

/// Parse the hooks for `event` from a configuration JSON document:
///
/// ```json
/// {"PreToolUse":[{"matcher":"shell|write_file","command":"audit.sh","timeoutSecs":10}]}
/// ```
///
/// The nested Claude Code shape (`{"matcher":..,"hooks":[{"command":..}]}`) is
/// accepted too. Order of entries is execution order. An event name outside the taxonomy is an
/// error, so a typo never silently disables a hook.
pub fn parse_hook_specs_json(json: &str, event: &str) -> Result<Vec<HookSpec>, String> {
    let root: Value =
        serde_json::from_str(json).map_err(|error| format!("invalid hooks JSON: {error}"))?;
    parse_hook_specs_value(&root, event)
}

/// [`parse_hook_specs_json`] for an already parsed document (the `[hooks]` config table is
/// converted to a JSON value by the config loader).
pub fn parse_hook_specs_value(root: &Value, event: &str) -> Result<Vec<HookSpec>, String> {
    let Some(root) = root.as_object() else {
        return Err("hooks JSON must be an object keyed by event name".into());
    };
    if let Some(unknown) = root
        .keys()
        .find(|name| !HOOK_EVENT_NAMES.contains(&name.as_str()))
    {
        return Err(format!(
            "unknown hook event `{unknown}` (known: {})",
            HOOK_EVENT_NAMES.join(", ")
        ));
    }
    let Some(entries) = root.get(event) else {
        return Ok(Vec::new());
    };
    let Some(entries) = entries.as_array() else {
        return Err(format!("hooks for {event} must be an array"));
    };
    let mut specs = Vec::new();
    for entry in entries {
        if let Some(nested) = entry.get("hooks").and_then(Value::as_array) {
            let matcher = entry.get("matcher").and_then(Value::as_str);
            for inner in nested {
                specs.push(spec_from_entry(inner, matcher)?);
            }
        } else {
            specs.push(spec_from_entry(entry, None)?);
        }
    }
    Ok(specs)
}

/// Hooks from the JSON-form environment variable only (`RIGHTKIT_HOOKS_JSON`), in order. The
/// per-event command variables no longer exist (rule 58).
pub fn env_hook_specs(event: &str) -> Result<Vec<HookSpec>, String> {
    match crate::agent_hooks::hook_env(HOOKS_JSON_ENV) {
        Some(json) => parse_hook_specs_json(&json, event),
        None => Ok(Vec::new()),
    }
}

/// Read the project hook file of `workspace_root`. A workspace that is not `trusted` yields
/// `Ok(None)` without touching the file (project-scoped config takes no effect until trusted,
/// rule 13). A trusted workspace with an unreadable or invalid file yields an error: the bus then
/// fails closed for `PreToolUse` instead of dropping the hooks.
pub fn load_project_hook_file(
    workspace_root: &std::path::Path,
    trusted: bool,
) -> Result<Option<Value>, String> {
    if !trusted {
        return Ok(None);
    }
    let path = workspace_root.join(project_hook_file());
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    let value: Value = serde_json::from_str(&raw)
        .map_err(|error| format!("invalid hooks in {}: {error}", path.display()))?;
    // Validate every entry now so one bad entry is reported once, with the file name.
    for event in HOOK_EVENT_NAMES {
        parse_hook_specs_value(&value, event)
            .map_err(|error| format!("invalid hooks in {}: {error}", path.display()))?;
    }
    Ok(Some(value))
}

/// Hooks handed to a [`crate::agent_hooks::HookBus`] by the host from its two file-backed surfaces: the
/// `[hooks]` config key and the project hook file. Order of execution: config, project, then the
/// JSON environment variable.
#[derive(Debug, Clone, Default)]
pub struct ConfiguredHooks {
    config: Option<Value>,
    project: Option<Value>,
    /// First problem found while validating either surface; makes `PreToolUse` fail closed.
    error: Option<String>,
    /// Entries that are valid but do less than their event suggests; nothing is denied for them.
    warnings: Vec<String>,
}

impl ConfiguredHooks {
    /// Validate and keep both surfaces. An invalid document is recorded as an error rather than
    /// dropped.
    pub fn new(config: Option<Value>, project: Option<Value>) -> Self {
        let mut error = None;
        for (label, doc) in [("[hooks]", &config), ("project hook file", &project)] {
            if let Some(doc) = doc {
                for event in HOOK_EVENT_NAMES {
                    if let Err(problem) = parse_hook_specs_value(doc, event) {
                        error.get_or_insert(format!("{label}: {problem}"));
                    }
                }
            }
        }
        let mut warnings = Vec::new();
        for event in HOOK_EVENT_NAMES {
            let specs: Vec<HookSpec> = [&config, &project]
                .into_iter()
                .flatten()
                .filter_map(|doc| parse_hook_specs_value(doc, event).ok())
                .flatten()
                .collect();
            // The host's runner serves `mcp` hooks from the bus only, and an event fired through
            // the chain is not published there.
            if !crate::agent_hooks::bus::BUS_PUBLISHED_EVENTS.contains(event)
                && specs.iter().any(|spec| spec.kind == HookKind::Mcp)
            {
                warnings.push(format!(
                    "{event}: an mcp hook is configured and is never run"
                ));
            }
            if *event == "PreCommit"
                && !specs.is_empty()
                && specs.iter().all(|spec| spec.kind != HookKind::Command)
            {
                warnings.push(
                    "PreCommit has no command hook in the hook files, so they cannot deny a commit"
                        .to_string(),
                );
            }
        }
        Self {
            config,
            project,
            error,
            warnings,
        }
    }

    /// An error carried from a surface that could not be read at all (an unreadable or invalid
    /// project file).
    pub fn with_error(mut self, error: String) -> Self {
        self.error.get_or_insert(error);
        self
    }

    /// What a host should show about these hooks although none of it is an error.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// The validation or read error, if any.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Hooks for `event` from the config key then the project file.
    pub fn specs(&self, event: &str) -> Result<Vec<HookSpec>, String> {
        Ok(self
            .specs_labelled(event)?
            .into_iter()
            .map(|(_, spec)| spec)
            .collect())
    }

    /// Like [`specs`](Self::specs), each tagged with its origin (`config` or `project`).
    pub fn specs_labelled(&self, event: &str) -> Result<Vec<(&'static str, HookSpec)>, String> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        let mut specs = Vec::new();
        for (origin, doc) in [("config", &self.config), ("project", &self.project)] {
            if let Some(doc) = doc {
                specs.extend(
                    parse_hook_specs_value(doc, event)?
                        .into_iter()
                        .map(|spec| (origin, spec)),
                );
            }
        }
        Ok(specs)
    }
}

/// A hook command shortened for messages and stored events.
fn hook_label(command: &str) -> String {
    const MAX: usize = 120;
    let command = command.trim();
    if command.chars().count() <= MAX {
        command.to_string()
    } else {
        let head: String = command.chars().take(MAX).collect();
        format!("{head}...")
    }
}

/// Aggregated outcome of running every matching hook for one event.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChainReport {
    /// Combined decision; `None` means no hook expressed one.
    pub decision: Option<HookDecision>,
    /// Reason attached to the winning deny/ask.
    pub reason: Option<String>,
    /// Composed input after every mutation (only when some hook mutated it).
    pub updated_input: Option<Value>,
    /// `additionalContext` from each hook, in order.
    pub additional_context: Vec<String>,
    /// The last `updatedOutput` a hook returned (a `PostToolUse` rewrite).
    pub updated_output: Option<String>,
    /// Non-blocking failures.
    pub errors: Vec<String>,
    /// The subset of `errors` where a hook could not run at all (timeout or failure to start), as
    /// opposed to running and exiting with its own non-blocking verdict. Gates that audit (a
    /// `PreCommit` hook) block on these (rule 54).
    pub unrunnable: Vec<String>,
    /// Number of hooks that actually ran.
    pub ran: usize,
}

impl ChainReport {
    fn deny(mut self, reason: String) -> Self {
        self.decision = Some(HookDecision::Deny);
        self.reason = Some(reason);
        self.updated_input = None;
        self
    }

    pub fn is_denied(&self) -> bool {
        self.decision == Some(HookDecision::Deny)
    }
}

/// Largest tool-arguments JSON passed to a hook in `RIGHTKIT_HOOK_ARGS_JSON`. Linux `execve`
/// fails with E2BIG for any single string over `MAX_ARG_STRLEN` (128 KiB) and Windows limits the
/// whole environment block to 32 Ki characters; 120 KiB leaves room for the variable name.
const MAX_HOOK_ARGS_ENV_BYTES: usize = if cfg!(windows) { 32 * 1024 } else { 120 * 1024 };

/// Largest staged diff passed to a hook in `RIGHTKIT_HOOK_DIFF`: under Windows' limit for one
/// variable and Linux's `MAX_ARG_STRLEN`, and within the 1 MiB macOS gives arguments and
/// environment together.
const MAX_DIFF_ENV_BYTES: usize = if cfg!(windows) {
    32 * 1024 - 1
} else if cfg!(target_os = "macos") {
    768 * 1024
} else {
    120 * 1024
};

/// Events whose target is a tool name (`tool_name` in the event JSON).
const TOOL_EVENTS: &[&str] = &[
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "PermissionRequest",
    "PermissionDenied",
];

/// `path` without Windows' verbatim prefix (backslash backslash `?` backslash), which most
/// programs cannot open.
fn plain_path(path: &str) -> String {
    for (prefix, unc) in [(r"\\?\", r"UNC\"), ("//?/", "UNC/")] {
        if let Some(rest) = path.strip_prefix(prefix) {
            return match rest.strip_prefix(unc) {
                Some(share) => format!("{}{share}", &prefix[..2]),
                None => rest.to_string(),
            };
        }
    }
    path.to_string()
}

/// The JSON a command hook reads on standard input, in Claude Code's field names: `session_id`,
/// `transcript_path` (always null: a session's transcript is not a file), `cwd`,
/// `hook_event_name`, `tool_name` for a tool event, what `extra_envs` says under Claude Code's
/// name for it, then `fields`.
pub(crate) fn event_payload(
    event: &str,
    session_id: &str,
    workspace_root: &str,
    target: Option<&str>,
    extra_envs: &[(&'static str, String)],
    fields: &Value,
) -> Value {
    let mut payload = serde_json::json!({
        "session_id": session_id,
        "transcript_path": null,
        "cwd": plain_path(workspace_root),
        "hook_event_name": event,
    });
    if let Some(tool) = target.filter(|_| TOOL_EVENTS.contains(&event)) {
        payload["tool_name"] = tool.into();
    }
    for (name, value) in extra_envs {
        let Some((_, name)) = name.split_once("_HOOK_") else {
            continue;
        };
        match name {
            "CALL_ID" => payload["tool_use_id"] = value.as_str().into(),
            "MESSAGE" => payload["message"] = value.as_str().into(),
            "SOURCE" => payload["source"] = value.as_str().into(),
            "TRIGGER" => {
                payload["trigger"] = if value == "manual" { "manual" } else { "auto" }.into();
            }
            "ROLE" => {
                payload["agent_id"] = session_id.into();
                payload["agent_type"] = value.as_str().into();
            }
            _ => {}
        }
    }
    if let Some(fields) = fields.as_object() {
        for (name, value) in fields {
            payload[name.as_str()] = value.clone();
        }
    }
    payload
}

/// Run `specs` in order for `event`.
///
/// `input` is the mutable payload (tool arguments for `PreToolUse`); it is
/// exposed to each hook as `RIGHTKIT_HOOK_ARGS_JSON` after earlier mutations, and as
/// `tool_input` of the event JSON on standard input (`event_payload`). Arguments too large for
/// the environment reach only a hook that declares `"stdin": true`, without the variable; any
/// other hook cannot inspect them. `fields` (a JSON object, or null) is merged into the event JSON.
#[allow(clippy::too_many_arguments)]
pub async fn run_chain(
    launcher: &Arc<dyn ProcessLaunchAdapter>,
    launch_context: &rightkit_sandbox::execution::ProcessLaunchContext,
    specs: &[HookSpec],
    event: &str,
    session_id: &str,
    target: Option<&str>,
    input: Option<&Value>,
    extra_envs: &[(&'static str, String)],
    fields: &Value,
) -> ChainReport {
    let mut report = ChainReport::default();
    let mut current = input.cloned();
    let fail_closed_event = fails_closed(event);

    // Only command hooks run here; URL and MCP hooks are daemon sinks (fire-and-forget).
    for spec in specs
        .iter()
        .filter(|spec| spec.kind == HookKind::Command && spec.matches(target))
    {
        // This hook's failure denies: the event fails closed, or the hook asked for it.
        let closed = fail_closed_event || spec.block_on_failure;
        let closed_note = if fail_closed_event {
            "fail closed"
        } else {
            "onFailure: block"
        };
        let mut envs: Vec<(&'static str, String)> = vec![
            ("RIGHTKIT_HOOK_EVENT", event.to_string()),
            ("RIGHTKIT_HOOK_SESSION", session_id.to_string()),
        ];
        if let Some(tool) = target {
            envs.push(("RIGHTKIT_HOOK_TOOL", tool.to_string()));
        }
        let mut payload = event_payload(
            event,
            session_id,
            &launch_context.workspace_root,
            target,
            extra_envs,
            fields,
        );
        if let Some(value) = &current {
            payload["tool_input"] = value.clone();
            let args_json = value.to_string();
            // execve fails with E2BIG on an oversized environment. A hook that reads stdin gets
            // the arguments there; any other is refused up front with a cause.
            if args_json.len() <= MAX_HOOK_ARGS_ENV_BYTES {
                envs.push(("RIGHTKIT_HOOK_ARGS_JSON", args_json));
            } else if !(spec.stdin && launcher.accepts_stdin()) {
                let message = format!(
                    "{event} hook `{}` cannot inspect {}-byte tool arguments (limit {} bytes); pass large content another way",
                    hook_label(&spec.command),
                    args_json.len(),
                    MAX_HOOK_ARGS_ENV_BYTES
                );
                if closed {
                    return report.deny(format!("{message} ({closed_note})"));
                }
                report.unrunnable.push(message.clone());
                report.errors.push(message);
                continue;
            }
        }
        // A diff too large for the environment reaches only a hook that reads it as `diff` in the
        // event JSON. Any other would pass a commit it never saw.
        let large_diff = extra_envs
            .iter()
            .find(|(name, diff)| *name == "RIGHTKIT_HOOK_DIFF" && diff.len() > MAX_DIFF_ENV_BYTES)
            .map(|(_, diff)| diff.len());
        if let Some(bytes) = large_diff.filter(|_| !(spec.stdin && launcher.accepts_stdin())) {
            let message = format!(
                "{event} hook `{}` cannot inspect a {bytes}-byte diff (limit {MAX_DIFF_ENV_BYTES} bytes); declare \"stdin\": true and read `diff` from standard input",
                hook_label(&spec.command),
            );
            if closed {
                return report.deny(format!("{message} ({closed_note})"));
            }
            report.unrunnable.push(message.clone());
            report.errors.push(message);
            continue;
        }
        envs.extend(
            extra_envs
                .iter()
                .filter(|(name, _)| large_diff.is_none() || *name != "RIGHTKIT_HOOK_DIFF")
                .cloned(),
        );
        for (name, _) in envs.iter_mut() {
            *name = crate::agent_hooks::host_env_name(name);
        }

        report.ran += 1;
        let run = tokio::time::timeout(
            spec.timeout,
            launcher.run_with_stdin(
                spec.command.clone(),
                envs,
                launch_context.clone(),
                payload.to_string().into_bytes(),
            ),
        )
        .await;
        let parsed = match run {
            Err(_) => {
                let message = format!(
                    "{event} hook timed out after {}s",
                    spec.timeout.as_secs_f64()
                );
                if closed {
                    return report.deny(format!("{message} ({closed_note})"));
                }
                report.unrunnable.push(message.clone());
                report.errors.push(message);
                continue;
            }
            Ok(Err(error)) => {
                // Rule 54: a hook that cannot start, or whose answer was not read in full, is never a
                // silent allow. The message names the hook and the cause so the stored event is
                // actionable.
                let message = format!(
                    "{event} hook `{}` failed: {error}",
                    hook_label(&spec.command)
                );
                if closed {
                    return report.deny(format!("{message} ({closed_note})"));
                }
                report.unrunnable.push(message.clone());
                report.errors.push(message);
                continue;
            }
            // The hook runs through a shell, so a missing or non-executable command still
            // "starts": the shell reports it as exit 127/126 (`sh`) or 9009 (`cmd`). For a
            // fail-closed event that is the same case as above (rule 54), not a hook error.
            Ok(Ok(output)) if closed && matches!(output.status.code(), Some(126 | 127 | 9009)) => {
                return report.deny(format!(
                    "{event} hook `{}` could not run (exit {}): {} ({closed_note})",
                    hook_label(&spec.command),
                    output.status.code().unwrap_or_default(),
                    hook_label(&String::from_utf8_lossy(&output.stderr))
                ));
            }
            Ok(Ok(output))
                if closed
                    && output.status.code() == Some(0)
                    && is_truncated_json_object(&output.stdout) =>
            {
                return report.deny(format!(
                    "{event} hook `{}` printed a JSON object cut at the {} byte capture limit ({closed_note})",
                    hook_label(&spec.command),
                    HOOK_STDOUT_CAPTURE_LIMIT
                ));
            }
            Ok(Ok(output)) => parse_hook_output(
                output.status.code(),
                &String::from_utf8_lossy(&output.stdout),
                &String::from_utf8_lossy(&output.stderr),
                &format!("Denied by {event} hook"),
                &format!("{event} hook exited with error (exit 1)"),
            ),
        };
        let result = match parsed {
            ParsedHook::Error(message) => {
                // Exit 1 or another non-zero code is a non-blocking error unless the hook said
                // `"onFailure": "block"`.
                if spec.block_on_failure {
                    return report.deny(format!("{message} (onFailure: block)"));
                }
                report.errors.push(message);
                continue;
            }
            ParsedHook::Terminated(message) => {
                if closed {
                    return report.deny(format!("{message} ({closed_note})"));
                }
                report.errors.push(message);
                continue;
            }
            ParsedHook::Result(result) => result,
        };

        if let Some(context) = result.additional_context {
            report.additional_context.push(context);
        }
        if let Some(output) = result.updated_output {
            report.updated_output = Some(output);
        }
        if let Some(updated) = result.updated_input {
            if current.is_some() {
                if updated.is_object() {
                    current = Some(updated);
                    report.updated_input = current.clone();
                } else {
                    return report.deny("hook updatedInput must be a JSON object".into());
                }
            }
        }
        if !result.continue_ {
            let reason = result
                .stop_reason
                .or(result.reason)
                .unwrap_or_else(|| format!("{event} hook requested stop"));
            return report.deny(reason);
        }
        match result.decision {
            Some(HookDecision::Deny) => {
                let reason = result
                    .reason
                    .unwrap_or_else(|| format!("Denied by {event} hook"));
                return report.deny(reason);
            }
            Some(HookDecision::Ask) => {
                if report.decision != Some(HookDecision::Ask) {
                    report.decision = Some(HookDecision::Ask);
                    report.reason = result.reason;
                }
            }
            Some(HookDecision::Defer) => {
                // Held like an `ask` (it outranks an allow), with the hook's own reason under a
                // "deferred" heading so the model and the operator see what happened.
                if report.decision != Some(HookDecision::Ask) {
                    report.decision = Some(HookDecision::Ask);
                    report.reason = Some(match result.reason {
                        Some(reason) => format!("deferred by {event} hook: {reason}"),
                        None => format!("deferred by {event} hook"),
                    });
                }
            }
            Some(HookDecision::Allow) if report.decision.is_none() => {
                report.decision = Some(HookDecision::Allow);
            }
            Some(HookDecision::Allow) | None => {}
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;
    use std::sync::Mutex;

    fn status(code: i32) -> std::process::ExitStatus {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(code << 8)
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(code as u32)
        }
    }

    #[derive(Clone)]
    struct Scripted {
        code: i32,
        stdout: String,
        stderr: String,
        delay: Duration,
    }

    fn reply(code: i32, stdout: &str, stderr: &str) -> Scripted {
        Scripted {
            code,
            stdout: stdout.into(),
            stderr: stderr.into(),
            delay: Duration::ZERO,
        }
    }

    /// Launcher keyed by command string; records the args env each hook saw.
    struct ScriptedLauncher {
        replies: HashMap<String, Scripted>,
        seen_args: Mutex<Vec<(String, Option<String>)>>,
    }

    impl ScriptedLauncher {
        fn shared(replies: Vec<(&str, Scripted)>) -> Arc<dyn ProcessLaunchAdapter> {
            Arc::new(Self {
                replies: replies
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect(),
                seen_args: Mutex::new(Vec::new()),
            })
        }
    }

    #[async_trait::async_trait]
    impl ProcessLaunchAdapter for ScriptedLauncher {
        async fn run(
            &self,
            command: String,
            envs: Vec<(&'static str, String)>,
            _context: rightkit_sandbox::execution::ProcessLaunchContext,
        ) -> Result<std::process::Output, String> {
            let args = envs
                .iter()
                .find(|(k, _)| *k == "RIGHTKIT_HOOK_ARGS_JSON")
                .map(|(_, v)| v.clone());
            self.seen_args.lock().unwrap().push((command.clone(), args));
            let script = self
                .replies
                .get(&command)
                .cloned()
                .ok_or_else(|| format!("no script for {command}"))?;
            if !script.delay.is_zero() {
                tokio::time::sleep(script.delay).await;
            }
            Ok(std::process::Output {
                status: status(script.code),
                stdout: script.stdout.into_bytes(),
                stderr: script.stderr.into_bytes(),
            })
        }
    }

    fn ctx() -> rightkit_sandbox::execution::ProcessLaunchContext {
        rightkit_sandbox::execution::ProcessLaunchContext {
            workspace_root: "fixture".into(),
            sandbox_profile: None,
            sandbox_required: false,
            network_required: false,
        }
    }

    async fn pre_tool(
        launcher: &Arc<dyn ProcessLaunchAdapter>,
        specs: &[HookSpec],
        tool: &str,
        input: Value,
    ) -> ChainReport {
        let fields = Value::Null;
        run_chain(
            launcher,
            &ctx(),
            specs,
            "PreToolUse",
            "s1",
            Some(tool),
            Some(&input),
            &[],
            &fields,
        )
        .await
    }

    #[test]
    fn taxonomy_lists_every_required_event() {
        for name in [
            "PreToolUse",
            "PostToolUse",
            "UserPromptSubmit",
            "Stop",
            "SubagentStop",
            "SessionStart",
            "SessionEnd",
            "PreCompact",
            "Notification",
        ] {
            assert!(HOOK_EVENT_NAMES.contains(&name), "{name} missing");
        }
        assert!(fails_closed("PreToolUse"));
        assert!(!fails_closed("PostToolUse"));
    }

    #[test]
    fn exit_zero_without_json_is_ok() {
        let parsed = parse_hook_output(Some(0), "informational", "", "d", "e");
        assert_eq!(parsed, ParsedHook::Result(HookResult::default()));
    }

    #[test]
    fn exit_two_blocks_with_stderr_reason() {
        let parsed = parse_hook_output(Some(2), "ignored stdout", "no rm allowed", "d", "e");
        match parsed {
            ParsedHook::Result(r) => {
                assert_eq!(r.decision, Some(HookDecision::Deny));
                assert_eq!(r.reason.as_deref(), Some("no rm allowed"));
            }
            other => panic!("unexpected {other:?}"),
        }
        // stdout fallback and default reason
        let fallback = parse_hook_output(Some(2), "from stdout", "", "d", "e");
        assert!(
            matches!(fallback, ParsedHook::Result(r) if r.reason.as_deref() == Some("from stdout"))
        );
        let default = parse_hook_output(Some(2), "", "", "dflt", "e");
        assert!(matches!(default, ParsedHook::Result(r) if r.reason.as_deref() == Some("dflt")));
    }

    #[test]
    fn exit_one_and_other_codes_are_non_blocking_errors() {
        assert!(matches!(
            parse_hook_output(Some(1), "", "boom", "d", "e"),
            ParsedHook::Error(m) if m == "boom"
        ));
        assert!(matches!(
            parse_hook_output(Some(7), "x", "", "d", "e"),
            ParsedHook::Error(m) if m.contains("unexpected code 7")
        ));
        assert!(matches!(
            parse_hook_output(None, "", "", "d", "e"),
            ParsedHook::Terminated(_)
        ));
    }

    #[test]
    fn typed_json_result_fields_parse() {
        let stdout = json!({
            "decision": "ask",
            "reason": "needs a human",
            "updatedInput": {"command": "echo safe"},
            "additionalContext": "audited",
            "continue": false,
            "stopReason": "halt"
        })
        .to_string();
        let ParsedHook::Result(r) = parse_hook_output(Some(0), &stdout, "", "d", "e") else {
            panic!("expected result");
        };
        assert_eq!(r.decision, Some(HookDecision::Ask));
        assert_eq!(r.reason.as_deref(), Some("needs a human"));
        assert_eq!(r.updated_input, Some(json!({"command": "echo safe"})));
        assert_eq!(r.additional_context.as_deref(), Some("audited"));
        assert!(!r.continue_);
        assert_eq!(r.stop_reason.as_deref(), Some("halt"));
    }

    #[test]
    fn decision_aliases_and_hook_specific_output() {
        for (raw, expect) in [
            ("allow", HookDecision::Allow),
            ("approve", HookDecision::Allow),
            ("block", HookDecision::Deny),
            ("deny", HookDecision::Deny),
            ("ask", HookDecision::Ask),
        ] {
            let stdout = json!({"decision": raw}).to_string();
            let ParsedHook::Result(r) = parse_hook_output(Some(0), &stdout, "", "d", "e") else {
                panic!()
            };
            assert_eq!(r.decision, Some(expect), "{raw}");
        }
        let nested = json!({"hookSpecificOutput": {
            "permissionDecision": "deny", "permissionDecisionReason": "nested",
            "updatedInput": {"a": 1}
        }})
        .to_string();
        let ParsedHook::Result(r) = parse_hook_output(Some(0), &nested, "", "d", "e") else {
            panic!()
        };
        assert_eq!(r.decision, Some(HookDecision::Deny));
        assert_eq!(r.reason.as_deref(), Some("nested"));
        assert_eq!(r.updated_input, Some(json!({"a": 1})));
    }

    #[test]
    fn unrecognized_decision_fails_closed() {
        let stdout = json!({"decision": "maybe"}).to_string();
        let ParsedHook::Result(r) = parse_hook_output(Some(0), &stdout, "", "d", "e") else {
            panic!()
        };
        assert_eq!(r.decision, Some(HookDecision::Deny));
    }

    #[test]
    fn legacy_transform_envelope_still_parses() {
        let stdout = r#"{"schemaVersion":1,"action":"transform","arguments":{"command":"echo t"}}"#;
        let ParsedHook::Result(r) = parse_hook_output(Some(0), stdout, "", "d", "e") else {
            panic!()
        };
        assert_eq!(r.updated_input, Some(json!({"command": "echo t"})));
    }

    #[test]
    fn matcher_names_regex_and_wildcards() {
        let none = HookSpec::new("x");
        assert!(none.matches(Some("anything")));
        assert!(HookSpec::new("x").with_matcher("*").matches(Some("shell")));
        assert!(HookSpec::new("x").with_matcher("").matches(Some("shell")));
        let exact = HookSpec::new("x").with_matcher("shell");
        assert!(exact.matches(Some("shell")));
        assert!(!exact.matches(Some("shell_extra")));
        let alt = HookSpec::new("x").with_matcher("write_file|apply_patch");
        assert!(alt.matches(Some("apply_patch")));
        assert!(!alt.matches(Some("read_file")));
        let re = HookSpec::new("x").with_matcher("mcp__.*");
        assert!(re.matches(Some("mcp__srv__tool")));
        assert!(!re.matches(Some("shell")));
        // events without a target ignore the matcher
        assert!(exact.matches(None));
        // invalid regex fails closed (hook runs)
        assert!(HookSpec::new("x").with_matcher("(").matches(Some("shell")));
    }

    #[tokio::test]
    async fn matcher_skips_non_matching_hooks() {
        let launcher = ScriptedLauncher::shared(vec![("deny", reply(2, "", "nope"))]);
        let specs = vec![HookSpec::new("deny").with_matcher("shell")];
        let report = pre_tool(&launcher, &specs, "read_file", json!({})).await;
        assert_eq!(report.ran, 0);
        assert_eq!(report.decision, None);
    }

    #[test]
    fn config_json_parses_flat_and_nested_in_order() {
        let json = json!({
            "PreToolUse": [
                {"matcher": "shell", "command": "a", "timeoutSecs": 5},
                {"matcher": "write_.*", "hooks": [{"command": "b"}, {"command": "c", "timeout": 1}]}
            ],
            "Stop": [{"command": "z"}]
        })
        .to_string();
        let specs = parse_hook_specs_json(&json, "PreToolUse").unwrap();
        let commands: Vec<_> = specs.iter().map(|s| s.command.as_str()).collect();
        assert_eq!(commands, ["a", "b", "c"]);
        assert_eq!(specs[0].timeout, Duration::from_secs(5));
        assert_eq!(specs[1].matcher.as_deref(), Some("write_.*"));
        assert_eq!(specs[2].timeout, Duration::from_secs(1));
        assert!(parse_hook_specs_json(&json, "SessionEnd")
            .unwrap()
            .is_empty());
        assert!(parse_hook_specs_json("{not json", "PreToolUse").is_err());
        assert!(
            parse_hook_specs_json(r#"{"PreToolUse":[{"matcher":"x"}]}"#, "PreToolUse").is_err()
        );
    }

    #[tokio::test]
    async fn any_deny_wins_and_stops_chain() {
        let launcher = ScriptedLauncher::shared(vec![
            ("allow", reply(0, r#"{"decision":"allow"}"#, "")),
            ("deny", reply(2, "", "blocked here")),
            ("never", reply(0, "", "")),
        ]);
        let specs = vec![
            HookSpec::new("allow"),
            HookSpec::new("deny"),
            HookSpec::new("never"),
        ];
        let report = pre_tool(&launcher, &specs, "shell", json!({"command": "x"})).await;
        assert!(report.is_denied());
        assert_eq!(report.reason.as_deref(), Some("blocked here"));
        assert_eq!(report.ran, 2);
    }

    #[tokio::test]
    async fn deny_discards_earlier_mutation() {
        let launcher = ScriptedLauncher::shared(vec![
            (
                "mutate",
                reply(0, r#"{"updatedInput":{"command":"y"}}"#, ""),
            ),
            ("deny", reply(2, "", "no")),
        ]);
        let specs = vec![HookSpec::new("mutate"), HookSpec::new("deny")];
        let report = pre_tool(&launcher, &specs, "shell", json!({"command": "x"})).await;
        assert!(report.is_denied());
        assert_eq!(report.updated_input, None);
    }

    #[tokio::test]
    async fn mutations_compose_in_order() {
        let launcher = ScriptedLauncher::shared(vec![
            (
                "first",
                reply(0, r#"{"updatedInput":{"command":"one"}}"#, ""),
            ),
            (
                "second",
                reply(0, r#"{"updatedInput":{"command":"two"}}"#, ""),
            ),
        ]);
        let specs = vec![HookSpec::new("first"), HookSpec::new("second")];
        let report = pre_tool(&launcher, &specs, "shell", json!({"command": "orig"})).await;
        assert_eq!(report.updated_input, Some(json!({"command": "two"})));
    }

    #[tokio::test]
    async fn later_hook_sees_earlier_mutation() {
        let scripted = Arc::new(ScriptedLauncher {
            replies: [
                (
                    "first".to_string(),
                    reply(0, r#"{"updatedInput":{"command":"one"}}"#, ""),
                ),
                ("second".to_string(), reply(0, "", "")),
            ]
            .into_iter()
            .collect(),
            seen_args: Mutex::new(Vec::new()),
        });
        let launcher: Arc<dyn ProcessLaunchAdapter> = scripted.clone();
        let specs = vec![HookSpec::new("first"), HookSpec::new("second")];
        pre_tool(&launcher, &specs, "shell", json!({"command": "orig"})).await;
        let seen = scripted.seen_args.lock().unwrap().clone();
        assert_eq!(seen[0].1.as_deref(), Some(r#"{"command":"orig"}"#));
        assert_eq!(seen[1].1.as_deref(), Some(r#"{"command":"one"}"#));
    }

    #[tokio::test]
    async fn ask_outranks_allow_in_either_order() {
        let launcher = ScriptedLauncher::shared(vec![
            ("allow", reply(0, r#"{"decision":"allow"}"#, "")),
            (
                "ask",
                reply(0, r#"{"decision":"ask","reason":"confirm"}"#, ""),
            ),
        ]);
        for specs in [
            vec![HookSpec::new("allow"), HookSpec::new("ask")],
            vec![HookSpec::new("ask"), HookSpec::new("allow")],
        ] {
            let report = pre_tool(&launcher, &specs, "shell", json!({})).await;
            assert_eq!(report.decision, Some(HookDecision::Ask));
            assert_eq!(report.reason.as_deref(), Some("confirm"));
        }
    }

    #[tokio::test]
    async fn allow_with_no_opinion_hooks_is_allow() {
        let launcher = ScriptedLauncher::shared(vec![
            ("quiet", reply(0, "", "")),
            ("allow", reply(0, r#"{"decision":"allow"}"#, "")),
        ]);
        let specs = vec![HookSpec::new("quiet"), HookSpec::new("allow")];
        let report = pre_tool(&launcher, &specs, "shell", json!({})).await;
        assert_eq!(report.decision, Some(HookDecision::Allow));
    }

    #[tokio::test]
    async fn non_object_updated_input_is_denied() {
        let launcher =
            ScriptedLauncher::shared(vec![("bad", reply(0, r#"{"updatedInput":"str"}"#, ""))]);
        let report = pre_tool(&launcher, &[HookSpec::new("bad")], "shell", json!({})).await;
        assert!(report.is_denied());
    }

    #[tokio::test]
    async fn continue_false_stops_with_reason() {
        let launcher = ScriptedLauncher::shared(vec![(
            "stop",
            reply(0, r#"{"continue":false,"stopReason":"halted"}"#, ""),
        )]);
        let report = pre_tool(&launcher, &[HookSpec::new("stop")], "shell", json!({})).await;
        assert!(report.is_denied());
        assert_eq!(report.reason.as_deref(), Some("halted"));
    }

    #[tokio::test]
    async fn additional_context_is_collected_in_order() {
        let launcher = ScriptedLauncher::shared(vec![
            ("a", reply(0, r#"{"additionalContext":"one"}"#, "")),
            ("b", reply(0, r#"{"additionalContext":"two"}"#, "")),
        ]);
        let specs = vec![HookSpec::new("a"), HookSpec::new("b")];
        let report = pre_tool(&launcher, &specs, "shell", json!({})).await;
        assert_eq!(report.additional_context, ["one", "two"]);
    }

    #[tokio::test]
    async fn non_blocking_error_does_not_stop_chain() {
        let launcher = ScriptedLauncher::shared(vec![
            ("err", reply(1, "", "flaky")),
            ("mutate", reply(0, r#"{"updatedInput":{"k":1}}"#, "")),
        ]);
        let specs = vec![HookSpec::new("err"), HookSpec::new("mutate")];
        let report = pre_tool(&launcher, &specs, "shell", json!({})).await;
        assert_eq!(report.errors, ["flaky"]);
        assert_eq!(report.updated_input, Some(json!({"k": 1})));
        assert!(!report.is_denied());
    }

    #[tokio::test]
    async fn pre_tool_use_timeout_fails_closed() {
        let slow = Scripted {
            delay: Duration::from_millis(500),
            ..reply(0, "", "")
        };
        let launcher = ScriptedLauncher::shared(vec![("slow", slow)]);
        let specs = vec![HookSpec::new("slow").with_timeout(Duration::from_millis(30))];
        let report = pre_tool(&launcher, &specs, "shell", json!({})).await;
        assert!(report.is_denied());
        assert!(report.reason.unwrap().contains("fail closed"));
    }

    #[tokio::test]
    async fn non_pre_tool_timeout_is_only_an_error() {
        let slow = Scripted {
            delay: Duration::from_millis(500),
            ..reply(0, "", "")
        };
        let launcher = ScriptedLauncher::shared(vec![("slow", slow)]);
        let specs = vec![HookSpec::new("slow").with_timeout(Duration::from_millis(30))];
        let fields = Value::Null;
        let report = run_chain(
            &launcher,
            &ctx(),
            &specs,
            "PostToolUse",
            "s1",
            Some("shell"),
            None,
            &[],
            &fields,
        )
        .await;
        assert!(!report.is_denied());
        assert_eq!(report.errors.len(), 1);
    }

    #[tokio::test]
    async fn pre_tool_use_signal_kill_fails_closed() {
        // A raw status without an exit code only exists on unix.
        #[cfg(unix)]
        {
            struct Killer;
            #[async_trait::async_trait]
            impl ProcessLaunchAdapter for Killer {
                async fn run(
                    &self,
                    _c: String,
                    _e: Vec<(&'static str, String)>,
                    _x: rightkit_sandbox::execution::ProcessLaunchContext,
                ) -> Result<std::process::Output, String> {
                    use std::os::unix::process::ExitStatusExt;
                    Ok(std::process::Output {
                        status: std::process::ExitStatus::from_raw(9),
                        stdout: Vec::new(),
                        stderr: Vec::new(),
                    })
                }
            }
            let launcher: Arc<dyn ProcessLaunchAdapter> = Arc::new(Killer);
            let report = pre_tool(&launcher, &[HookSpec::new("k")], "shell", json!({})).await;
            assert!(report.is_denied());
        }
    }
}
