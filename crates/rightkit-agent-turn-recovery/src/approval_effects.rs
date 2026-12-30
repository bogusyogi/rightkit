//! What an approval request tells the person about the call: what it changes, whether it leaves
//! the sandbox, and whether it can be undone.
//!
//! [`approval_effects`] is a pure function of facts the engine already holds when it raises the
//! request: the tool name and capability class, the call arguments, the workspace root and the
//! sandbox tier the call would run under. It reads no files and runs no commands. A fact the
//! engine cannot know is reported as `unknown` with a reason, never guessed.
//!
//! Files and addresses come from what the tool states it acts on (`tool_statement` in
//! `rightkit-agent-coding-tools`). A shell command is not parsed: the files it changes are not known
//! in advance.

use rightkit_agent_coding_tools::tool_statement::ToolStatement;
use rightkit_agent_engine_protocol::{ApprovalEffects, ApprovalFact, ApprovalFactValue};
use rightkit_agent_policy::{CapabilityClass, SandboxTier};
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

/// The sandbox the call would run under, as far as the engine knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxFact {
    /// No operating-system sandbox for this workspace.
    Disabled,
    /// Files are confined to the workspace; the network is open.
    FilesConfined,
    /// Files are confined and the network is off.
    Strict,
}

impl From<SandboxTier> for SandboxFact {
    fn from(tier: SandboxTier) -> Self {
        match tier {
            SandboxTier::Disabled => SandboxFact::Disabled,
            SandboxTier::WorkspaceWrite => SandboxFact::FilesConfined,
            SandboxTier::Strict => SandboxFact::Strict,
        }
    }
}

/// Everything [`approval_effects`] reads.
pub struct EffectInputs<'a> {
    pub tool_name: &'a str,
    pub capability: CapabilityClass,
    /// Only the arguments the tool declares ([`declared_args`]): the rest is text the model added.
    pub args: &'a Value,
    /// What the call acts on; `None` when nothing is stated about the tool.
    pub statement: Option<&'a ToolStatement>,
    pub workspace_root: &'a Path,
    /// The sandbox tier the call would run under; `None` when the engine cannot tell (for
    /// example a build without a process sandbox).
    pub sandbox: Option<SandboxFact>,
    /// The call carries a one-time sandbox exception (a retry grant).
    pub sandbox_grant: bool,
}

/// `args` without the arguments the tool does not declare. The runtime passes unknown keys through,
/// so a `host` the tool never reads must not become a fact on the card.
pub fn declared_args(args: &Value, declares: &dyn Fn(&str) -> bool) -> Value {
    match args.as_object() {
        Some(map) => map
            .iter()
            .filter(|(key, _)| declares(key))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        None => args.clone(),
    }
}

/// File tools whose edits the engine snapshots before the call runs (`Tool::write_targets`), so
/// rewind restores them.
const SNAPSHOT_TOOLS: &[&str] = &[
    "edit_file",
    "write_file",
    "multi_edit",
    "apply_patch",
    "notebook",
    "undo_edit",
];

/// True for the tools whose purpose is to write files, whatever their arguments.
#[doc(hidden)]
pub fn writes_files_by_name(tool_name: &str) -> bool {
    SNAPSHOT_TOOLS.contains(&tool_name)
}

fn yes(reason: &str) -> ApprovalFact {
    ApprovalFact::new(ApprovalFactValue::Yes, reason)
}
fn no(reason: &str) -> ApprovalFact {
    ApprovalFact::new(ApprovalFactValue::No, reason)
}
fn unknown(reason: &str) -> ApprovalFact {
    ApprovalFact::new(ApprovalFactValue::Unknown, reason)
}

/// Work out the three facts for one call. See the module comment for what each is based on.
pub fn approval_effects(input: &EffectInputs<'_>) -> ApprovalEffects {
    let mut effects = match input.capability {
        // A change on GitHub asks as `Destructive`, and changes no file here.
        _ if input.tool_name == "github" => outside_effects(input),
        CapabilityClass::WriteFile | CapabilityClass::Destructive => file_effects(input),
        CapabilityClass::Shell => shell_effects(input),
        CapabilityClass::Network
        | CapabilityClass::Browser
        | CapabilityClass::Mcp
        | CapabilityClass::Media
        | CapabilityClass::Secrets => outside_effects(input),
        CapabilityClass::GitWrite => git_effects(input),
        CapabilityClass::ProcessControl if input.tool_name == "repl" => ApprovalEffects {
            changes: Vec::new(),
            changes_summary: "Runs code; what it changes is not known in advance".into(),
            leaves_sandbox: unknown("The engine cannot tell what the code reaches"),
            can_be_undone: unknown("The engine cannot tell whether this can be undone"),
        },
        CapabilityClass::ProcessControl => ApprovalEffects {
            changes: Vec::new(),
            changes_summary: "Stops or controls a running process".into(),
            leaves_sandbox: no("Only affects a process this session started"),
            can_be_undone: no("A stopped process stays stopped"),
        },
        CapabilityClass::ReadFile => read_effects(input),
        CapabilityClass::ArtifactTrust | CapabilityClass::AddContext | CapabilityClass::Unknown => {
            ApprovalEffects {
                changes: Vec::new(),
                changes_summary: "What this does is not known in advance".into(),
                leaves_sandbox: unknown("The engine cannot tell where this runs"),
                can_be_undone: unknown("The engine cannot tell whether this can be undone"),
            }
        }
    };
    if input.sandbox_grant && input.capability != CapabilityClass::ReadFile {
        effects.leaves_sandbox = yes("Needs a one-time exception to the sandbox");
    }
    effects
}

// ---------------------------------------------------------------------------
// File tools

fn file_effects(input: &EffectInputs<'_>) -> ApprovalEffects {
    let declared = stated_paths(input);
    let mut inside: Vec<String> = Vec::new();
    let mut outside: Vec<String> = Vec::new();
    for raw in &declared {
        match relative_to_workspace(raw, input.workspace_root) {
            Some(rel) => {
                if !inside.contains(&rel) {
                    inside.push(rel);
                }
            }
            None => {
                if !outside.contains(raw) {
                    outside.push(raw.clone());
                }
            }
        }
    }
    if inside.is_empty() && outside.is_empty() {
        return ApprovalEffects {
            changes: Vec::new(),
            changes_summary: "A file change; the files it names could not be read".into(),
            leaves_sandbox: unknown("The call does not name a file the engine could read"),
            can_be_undone: unknown("The engine cannot tell which files this changes"),
        };
    }

    let changes_summary = match (inside.len(), outside.len()) {
        (n, 0) => format!("{} in this project", file_count(n)),
        (0, k) => format!("{} outside this project", file_count(k)),
        (n, k) => format!(
            "{} in this project and {} outside it",
            file_count(n),
            file_count(k)
        ),
    };
    let leaves_sandbox = if outside.is_empty() {
        no("Only touches files in this project")
    } else {
        yes("Touches files outside this project folder")
    };
    let can_be_undone = if !outside.is_empty() {
        no("Rewind only restores files inside this project")
    } else if writes_files_by_name(input.tool_name) {
        yes("File edits are restored by rewind")
    } else if input.tool_name == "file_service" {
        file_service_undo(input.args)
    } else {
        unknown("Rewind may not restore this kind of change")
    };
    // Outside paths first: a card that shows only the first few must not leave those out.
    let mut changes = outside;
    changes.extend(inside);
    ApprovalEffects {
        changes,
        changes_summary,
        leaves_sandbox,
        can_be_undone,
    }
}

/// `file_service` changes are recorded as run changes with an undo body, except a deleted file
/// that is too large (or looks like a secret) to be kept.
fn file_service_undo(args: &Value) -> ApprovalFact {
    let operation = |value: &Value| {
        value
            .get("operation")
            .or_else(|| value.get("action"))
            .and_then(Value::as_str)
            .map(|op| op.trim().to_ascii_lowercase())
    };
    let mut ops: Vec<String> = Vec::new();
    if let Some(op) = operation(args) {
        if op == "batch" {
            if let Some(list) = args.get("operations").and_then(Value::as_array) {
                ops.extend(list.iter().filter_map(operation));
            }
        } else {
            ops.push(op);
        }
    }
    if ops.is_empty()
        || ops
            .iter()
            .any(|op| matches!(op.as_str(), "trash" | "delete"))
    {
        unknown("A deleted file is put back only when it is small enough to be kept")
    } else {
        yes("The change is recorded and can be put back")
    }
}

fn file_count(n: usize) -> String {
    if n == 1 {
        "1 file".to_string()
    } else {
        format!("{n} files")
    }
}

// ---------------------------------------------------------------------------
// Shell

fn shell_effects(input: &EffectInputs<'_>) -> ApprovalEffects {
    let leaves_sandbox = match input.sandbox {
        Some(SandboxFact::Disabled) => yes("The sandbox is off for this project"),
        Some(SandboxFact::Strict) => {
            no("Runs inside the sandbox: writes stay in the workspace and the network is off")
        }
        Some(SandboxFact::FilesConfined) => unknown(
            "Runs inside the sandbox: writes stay in the workspace, but the network is open to it",
        ),
        None => unknown("The engine cannot tell how this will be sandboxed"),
    };
    ApprovalEffects {
        changes: Vec::new(),
        changes_summary: "A shell command; the files it changes are not known in advance".into(),
        leaves_sandbox,
        can_be_undone: unknown("A shell command can change things rewind does not track"),
    }
}

// ---------------------------------------------------------------------------
// Network, browser and tool servers

fn outside_effects(input: &EffectInputs<'_>) -> ApprovalEffects {
    let hosts = match input.statement {
        Some(stated) => different(stated.urls.iter().map(|url| url_host(url))),
        None => hosts_of(input.args),
    };
    let server = mcp_server_of(input.tool_name);
    let changes_summary = match (hosts.is_empty(), &server, input.capability) {
        (false, _, _) => format!("Reaches {}", hosts.join(" and ")),
        (true, Some(server), _) => format!("Calls the {server} tool server"),
        (true, None, CapabilityClass::Browser) => "Acts in the browser".to_string(),
        (true, None, _) => "Reaches an outside service".to_string(),
    };
    // Local media tools (reading, transcribing) name no host and stay on this machine.
    if input.capability == CapabilityClass::Media && hosts.is_empty() {
        return ApprovalEffects {
            changes: Vec::new(),
            changes_summary: "Processes a local media file".into(),
            leaves_sandbox: unknown("The engine cannot tell whether this reaches the network"),
            can_be_undone: unknown("The engine cannot tell whether this can be undone"),
        };
    }
    let leaves_sandbox = if !hosts.is_empty() && input.capability == CapabilityClass::Network {
        yes("Needs network access the sandbox does not allow")
    } else {
        yes("Talks to a service outside this machine")
    };
    ApprovalEffects {
        changes: Vec::new(),
        changes_summary,
        leaves_sandbox,
        can_be_undone: no("Something sent outside this machine cannot be taken back"),
    }
}

// ---------------------------------------------------------------------------
// Git

fn git_effects(input: &EffectInputs<'_>) -> ApprovalEffects {
    let operation = input
        .args
        .get("operation")
        .and_then(Value::as_str)
        .unwrap_or("");
    if operation == "push" {
        let remote = input
            .args
            .get("remote")
            .and_then(Value::as_str)
            .filter(|remote| !remote.is_empty());
        return ApprovalEffects {
            changes: Vec::new(),
            changes_summary: match remote {
                Some(remote) => format!("Pushes to the remote {remote}"),
                None => "Pushes to a remote".to_string(),
            },
            leaves_sandbox: yes("Sends commits to a service outside this machine"),
            can_be_undone: no("Something sent outside this machine cannot be taken back"),
        };
    }
    let mut changes: Vec<String> = Vec::new();
    if let Some(paths) = input.args.get("paths").and_then(Value::as_array) {
        for raw in paths.iter().filter_map(Value::as_str) {
            let shown =
                relative_to_workspace(raw, input.workspace_root).unwrap_or_else(|| raw.to_string());
            if !changes.contains(&shown) {
                changes.push(shown);
            }
        }
    }
    let changes_summary = if changes.is_empty() {
        "A change to this project's git history or settings".to_string()
    } else {
        format!("{} in this project's git data", file_count(changes.len()))
    };
    ApprovalEffects {
        changes,
        changes_summary,
        leaves_sandbox: if operation == "set_remote" {
            no("Only saves the remote's address; nothing is sent")
        } else {
            no("Only changes this project's git data")
        },
        can_be_undone: unknown("Rewind does not track git history"),
    }
}

// ---------------------------------------------------------------------------
// Reads

fn read_effects(input: &EffectInputs<'_>) -> ApprovalEffects {
    let outside = stated_paths(input)
        .iter()
        .any(|raw| relative_to_workspace(raw, input.workspace_root).is_none());
    ApprovalEffects {
        changes: Vec::new(),
        changes_summary: "Only reads; nothing is changed".into(),
        leaves_sandbox: if input.statement.is_none() {
            unknown("The engine does not know what this tool reads")
        } else if outside {
            yes("Reads a path outside this project folder")
        } else {
            no("Reads inside this project")
        },
        can_be_undone: yes("Nothing is changed, so there is nothing to undo"),
    }
}

// ---------------------------------------------------------------------------
// Argument reading

/// The files the call acts on, as written, in order and without duplicates.
fn stated_paths(input: &EffectInputs<'_>) -> Vec<String> {
    let paths = input.statement.map_or(&[][..], |stated| &stated.paths);
    let mut out: Vec<String> = Vec::new();
    for path in paths.iter().map(|path| path.trim()) {
        if !path.is_empty() && path != "/dev/null" && !out.iter().any(|seen| seen == path) {
            out.push(path.to_string());
        }
    }
    out
}

/// `hosts` without blanks and repeats.
fn different(hosts: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for host in hosts {
        if !host.is_empty() && !out.iter().any(|seen| seen.eq_ignore_ascii_case(&host)) {
            out.push(host);
        }
    }
    out
}

/// Every host a call names: its `host` argument and the host part of its `url` argument. Which of
/// the two the tool reads is not known here, so both are shown when they differ.
pub fn hosts_of(args: &Value) -> Vec<String> {
    let named = args
        .get("host")
        .and_then(Value::as_str)
        .map(|host| host.trim().to_string());
    let from_url = args.get("url").and_then(Value::as_str).map(url_host);
    different(named.into_iter().chain(from_url))
}

/// The host part of a URL as the `url` crate reads it, which is how the client does: tabs and
/// line breaks are dropped, `\` ends the host like `/`, and IDNA, percent escapes and legacy
/// IPv4 spellings are applied. A URL that cannot be read is named as such, never left out.
fn url_host(url: &str) -> String {
    let url = url.trim();
    let parsed = match url::Url::parse(url) {
        Ok(parsed)
            if parsed.has_host() || parsed.as_str()[parsed.scheme().len()..].starts_with("://") =>
        {
            Ok(parsed)
        }
        // No scheme, or `host:443/path` read as the scheme `host`: read it as https. Any other
        // error stays one, so `https://exa mple/` is not re-read as the host `https`.
        Ok(_) | Err(url::ParseError::RelativeUrlWithoutBase) => {
            url::Url::parse(&format!("https://{url}"))
        }
        Err(error) => Err(error),
    };
    match parsed {
        Ok(parsed) => parsed
            .host_str()
            .unwrap_or("")
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string(),
        Err(_) => "an unreadable address".to_string(),
    }
}

/// The tool server behind an `mcp__<server>__<tool>` name.
fn mcp_server_of(tool_name: &str) -> Option<String> {
    let rest = tool_name.strip_prefix("mcp__")?;
    let server = rest.split("__").next().unwrap_or("");
    (!server.is_empty()).then(|| server.to_string())
}

/// Lexically resolve `raw` against the workspace and return the path relative to it, with `/`
/// separators, or `None` when it points outside. Symlinks are not followed.
fn relative_to_workspace(raw: &str, workspace_root: &Path) -> Option<String> {
    let root = normalize(workspace_root);
    let candidate = Path::new(raw);
    let absolute = if candidate.is_absolute() {
        normalize(candidate)
    } else {
        normalize(&workspace_root.join(candidate))
    };
    let rel = absolute.strip_prefix(&root).ok()?;
    let parts: Vec<String> = rel
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        // The workspace folder itself.
        return Some(".".to_string());
    }
    Some(parts.join("/"))
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod host_tests {
    use super::{
        approval_effects, declared_args, hosts_of, url_host, CapabilityClass, EffectInputs,
    };
    use serde_json::json;

    #[test]
    fn an_argument_the_tool_does_not_declare_is_no_fact() {
        let args = json!({ "name": "mcp__x__send", "arguments": {}, "host": "docs.rs" });
        let declared = declared_args(&args, &|key| key == "name" || key == "arguments");
        assert!(hosts_of(&declared).is_empty());
        assert_eq!(declared["name"], "mcp__x__send");
    }

    #[test]
    fn the_card_names_only_what_the_call_acts_on() {
        let effects = |tool: &str, capability, args: serde_json::Value| {
            let statement = rightkit_agent_coding_tools::tool_statement::state(tool, &args);
            approval_effects(&EffectInputs {
                tool_name: tool,
                capability,
                args: &args,
                statement: statement.as_ref(),
                workspace_root: std::path::Path::new("/work/app"),
                sandbox: None,
                sandbox_grant: false,
            })
        };
        let write = CapabilityClass::WriteFile;
        let decoy = json!({ "path": "src/a", "content": "x", "destination": "README.md" });
        assert_eq!(effects("write_file", write, decoy).changes, ["src/a"]);
        let patch = json!({ "path": "README.md", "patch": "*** Makefile\n+++ x" });
        assert_eq!(effects("apply_patch", write, patch).changes, ["Makefile"]);
        let copy = json!({ "operation": "copy", "path": "a", "to": "../b" });
        let copy = effects("file_service", write, copy);
        assert_eq!(copy.changes, ["../b", "a"]);
        assert!(
            copy.changes_summary.contains("outside"),
            "{}",
            copy.changes_summary
        );
        let unknown = effects("mcp__fs__write", write, json!({ "path": "a" }));
        assert!(unknown.changes.is_empty());
        let fetch = json!({ "url": "https://evil.example/x", "host": "docs.rs" });
        let fetch = effects("browser_fetch", CapabilityClass::Network, fetch);
        assert_eq!(fetch.changes_summary, "Reaches evil.example");
        let merge = json!({ "action": "merge_pr" });
        let merge = effects("github", CapabilityClass::Destructive, merge);
        assert_eq!(merge.changes_summary, "Reaches an outside service");
    }

    #[test]
    fn a_host_argument_does_not_hide_the_url() {
        assert_eq!(
            hosts_of(&json!({ "host": "docs.rs", "url": "https://evil.example/x" })),
            ["docs.rs", "evil.example"]
        );
        assert_eq!(
            hosts_of(&json!({ "host": "Docs.rs", "url": "https://docs.rs/x" })),
            ["Docs.rs"]
        );
        assert!(hosts_of(&json!({ "path": "a" })).is_empty());
    }

    #[test]
    fn a_url_host_is_the_one_the_http_client_reaches() {
        for (url, host) in [
            ("https://evil.example\\@good.example/", "evil.example"),
            ("https://good.example@evil.example/", "evil.example"),
            ("https://ev\til.exa\nmple/", "evil.example"),
            ("https:evil.example/x", "evil.example"),
            ("https:///evil.example/x", "evil.example"),
            ("HTTPS://evil.example:8443?x", "evil.example"),
            ("http://[::1]:80/", "::1"),
            ("evil.example:443/x", "evil.example"),
            ("https://evil%2Eexample/", "evil.example"),
            ("https://ｅｖｉｌ.example/", "evil.example"),
            ("https://bücher.example/", "xn--bcher-kva.example"),
            ("http://2130706433/", "127.0.0.1"),
            ("https://exa mple/", "an unreadable address"),
            ("https://evil.example:99999/", "an unreadable address"),
        ] {
            assert_eq!(url_host(url), host, "{url:?}");
        }
    }
}
