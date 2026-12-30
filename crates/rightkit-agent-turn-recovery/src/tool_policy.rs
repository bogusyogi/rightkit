//! Tool-call policy helpers used by the session loop.
//!
//! `SessionEngine` owns permission flow and event emission; this module owns the
//! small pure helpers for extracting tool arguments, shell guardrails, and rule
//! targets.

use rightkit_agent_engine_protocol::ToolCall;
use rightkit_agent_policy::{
    keep_closing_slash, PathNames, PermissionDecision, PermissionMode, PermissionVerdict,
    RuleSource, ToolRuleTarget, WorkspaceTrust,
};

pub fn extract_path_arg(arguments_json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(arguments_json).ok()?;
    v.get("path")
        .and_then(|p| p.as_str())
        .map(|s| s.to_string())
}

pub fn extract_command_arg(arguments_json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(arguments_json).ok()?;
    v.get("command")
        .or_else(|| v.get("cmd"))
        .and_then(|p| p.as_str())
        .map(|s| s.to_string())
}

/// The command a shell call runs, chosen by the tool's true name. `None` for every other tool: an
/// extra `command` argument on `write_file` is text that tool never reads, so it must not name the
/// call on an approval card or become a session grant. `Bash` is a vendor CLI's name for its shell.
pub fn shell_command_arg(call: &ToolCall) -> Option<String> {
    extract_command_arg(&call.arguments_json).filter(|_| is_shell_tool(&call.name))
}

fn is_shell_tool(name: &str) -> bool {
    matches!(name, "shell" | "powershell" | "Bash" | "bash")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolGuardrailAction {
    Deny,
    RequireApproval,
}

#[derive(Debug, Clone)]
pub struct ToolGuardrailDecision {
    pub policy_id: &'static str,
    pub action: ToolGuardrailAction,
    pub reason: String,
}

pub fn pre_tool_approval_reason(
    verdict: &PermissionVerdict,
    guardrail: Option<&ToolGuardrailDecision>,
) -> String {
    if let Some(guardrail) = guardrail {
        format!("{}: {}", guardrail.policy_id, guardrail.reason)
    } else {
        format!("{}: {}", verdict.policy_source, verdict.reason)
    }
}

pub fn evaluate_tool_guardrails(call: &ToolCall) -> Option<ToolGuardrailDecision> {
    let shell = shell_call_of(call);
    let call = shell.as_ref().unwrap_or(call);
    if !matches!(call.name.as_str(), "shell" | "powershell") {
        return None;
    }

    let command = extract_command_arg(&call.arguments_json)?;
    shell_guardrail_decision(&command)
}

pub fn shell_guardrail_decision(command: &str) -> Option<ToolGuardrailDecision> {
    let normalized = normalize_shell_command(command);

    if is_fork_bomb(&normalized) {
        return Some(guardrail_deny(
            "guardrail.shell.fork_bomb",
            "fork bomb pattern detected",
        ));
    }
    if is_chmod_777(&normalized) {
        return Some(guardrail_deny(
            "guardrail.shell.chmod_777",
            "world-writable chmod 777 detected",
        ));
    }
    if is_pipe_to_shell(&normalized) {
        return Some(guardrail_ask(
            "guardrail.shell.pipe_to_shell",
            "download or stream piped into an interpreter",
        ));
    }
    if is_base64_decode_exec(&normalized) {
        return Some(guardrail_ask(
            "guardrail.shell.base64_decode_exec",
            "base64 decode chained into execution",
        ));
    }
    if normalized.contains("ld_preload=") {
        return Some(guardrail_ask(
            "guardrail.shell.ld_preload",
            "LD_PRELOAD environment injection detected",
        ));
    }
    if contains_shell_token(&normalized, "sudo") {
        return Some(guardrail_ask(
            "guardrail.shell.sudo",
            "sudo elevation detected",
        ));
    }
    if is_package_install(&normalized) {
        return Some(guardrail_ask(
            "guardrail.shell.package_install",
            "package installation command detected",
        ));
    }

    None
}

fn guardrail_deny(policy_id: &'static str, reason: impl Into<String>) -> ToolGuardrailDecision {
    ToolGuardrailDecision {
        policy_id,
        action: ToolGuardrailAction::Deny,
        reason: reason.into(),
    }
}

fn guardrail_ask(policy_id: &'static str, reason: impl Into<String>) -> ToolGuardrailDecision {
    ToolGuardrailDecision {
        policy_id,
        action: ToolGuardrailAction::RequireApproval,
        reason: reason.into(),
    }
}

fn normalize_shell_command(command: &str) -> String {
    let mut normalized = command
        .to_ascii_lowercase()
        .replace(['\r', '\n', '\t'], " ");
    while normalized.contains("  ") {
        normalized = normalized.replace("  ", " ");
    }
    normalized
}

fn is_pipe_to_shell(command: &str) -> bool {
    let pipes_to_interpreter = [
        "| sh",
        "| bash",
        "| zsh",
        "| dash",
        "| pwsh",
        "| powershell",
        "| iex",
        "| invoke-expression",
    ]
    .iter()
    .any(|needle| command.contains(needle));
    let downloads = [
        "curl",
        "wget",
        "irm",
        "iwr",
        "invoke-webrequest",
        "invoke-restmethod",
    ]
    .iter()
    .any(|needle| contains_shell_token(command, needle));

    pipes_to_interpreter && downloads
}

fn is_base64_decode_exec(command: &str) -> bool {
    let decodes = [
        "base64 -d",
        "base64 --decode",
        "frombase64string",
        "certutil -decode",
    ]
    .iter()
    .any(|needle| command.contains(needle));
    let executes = [
        "| sh",
        "| bash",
        "| pwsh",
        "| powershell",
        "| iex",
        "invoke-expression",
        "bash -c",
        "sh -c",
    ]
    .iter()
    .any(|needle| command.contains(needle));

    decodes && executes
}

fn is_fork_bomb(command: &str) -> bool {
    let compact = command.replace(' ', "");
    compact.contains(":(){:|:&};:") || compact.contains("function(){function|function&};function")
}

fn is_chmod_777(command: &str) -> bool {
    command.contains("chmod 777") || command.contains("chmod -r 777")
}

fn is_package_install(command: &str) -> bool {
    [
        "apt install",
        "apt-get install",
        "dnf install",
        "yum install",
        "apk add",
        "brew install",
        "choco install",
        "winget install",
        "scoop install",
        "npm install",
        "pnpm add",
        "yarn add",
        "pip install",
        "pip3 install",
        "cargo install",
    ]
    .iter()
    .any(|needle| command.contains(needle))
}

fn contains_shell_token(command: &str, token: &str) -> bool {
    command
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'))
        .any(|part| part == token)
}

/// The arguments of one call as permission rules see them: what the tool states it acts on
/// ([`rightkit_agent_coding_tools::tool_statement`]), never what an argument is called.
pub struct RuleArguments {
    /// Whether anything is stated about the tool. Without a statement no argument is known to be
    /// read, so none can satisfy an allow, while each one can still trigger a deny.
    pub stated: bool,
    /// What the call acts on. An allow must cover every one of these.
    pub read: RuleValues,
    /// What a deny looks at: `read`, or everything in the call when nothing is stated.
    pub every: RuleValues,
}

#[derive(Clone, Default)]
pub struct RuleValues {
    commands: Vec<String>,
    paths: Vec<String>,
    /// `(path, the ways to write it)`, once the workspace is known. Only rules look at these, so
    /// the protected-file globs do not judge the folders above the workspace.
    names: Vec<(String, PathNames)>,
}

/// Arguments that name a command or a path in most tools. They are searched for a deny in a call
/// about which nothing is stated.
const COMMAND_KEYS: [&str; 2] = ["command", "cmd"];
const PATH_KEYS: [&str; 12] = [
    "path",
    "file_path",
    "filePath",
    "notebook_path",
    "input_path",
    "output_path",
    "file",
    "source",
    "destination",
    "to",
    "new_path",
    "paths",
];

impl RuleValues {
    fn add_command(&mut self, value: Option<&serde_json::Value>) {
        if let Some(command) = value.and_then(|value| value.as_str()) {
            self.commands.push(command.to_string());
        }
    }

    fn add_path(&mut self, value: Option<&serde_json::Value>) {
        match value {
            Some(serde_json::Value::String(path)) => self.paths.push(path.clone()),
            Some(serde_json::Value::Array(list)) => self.paths.extend(
                list.iter()
                    .filter_map(|path| path.as_str())
                    .map(String::from),
            ),
            _ => {}
        }
    }

    /// Every command and path in `value`, at any depth.
    fn add_all(&mut self, value: &serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, value) in map {
                    if COMMAND_KEYS.contains(&key.as_str()) {
                        self.add_command(Some(value));
                    } else if PATH_KEYS.contains(&key.as_str()) {
                        self.add_path(Some(value));
                    }
                    self.add_all(value);
                }
            }
            serde_json::Value::Array(list) => list.iter().for_each(|value| self.add_all(value)),
            _ => {}
        }
    }

    /// The call split so that each command and each path is judged once: `(command, path)`. A call
    /// with at most one of each is one pair.
    pub fn pairs(&self) -> Vec<(Option<&str>, Option<&str>)> {
        let commands: Vec<&str> = self.commands.iter().map(String::as_str).collect();
        let paths: Vec<&str> = self.paths.iter().map(String::as_str).collect();
        let (command, path) = (commands.first().copied(), paths.first().copied());
        std::iter::once((command, path))
            .chain(
                commands
                    .iter()
                    .skip(1)
                    .map(|command| (Some(*command), path)),
            )
            .chain(paths.iter().skip(1).map(|path| (command, Some(*path))))
            .collect()
    }

    /// One rule target for each command and each path, or the bare tool when there is neither. A
    /// target never carries both: a rule matches one of them and would not look at the other.
    fn targets(&self, tool: &str) -> Vec<ToolRuleTarget> {
        let target = || ToolRuleTarget::new(tool);
        let mut targets: Vec<ToolRuleTarget> = self
            .commands
            .iter()
            .map(|command| target().with_command(command))
            .chain(self.paths.iter().map(|path| target().with_path(path)))
            .collect();
        if targets.is_empty() {
            targets.push(target());
        }
        targets
    }

    /// The ways to write `path`, if the disk was asked.
    pub fn names_of(&self, path: &str) -> Option<&PathNames> {
        self.names
            .iter()
            .find(|(original, _)| original == path)
            .map(|(_, names)| names)
    }

    /// The permission rule that decides one of [`Self::targets`].
    fn rule_for(
        &self,
        rules: &rightkit_agent_policy::RuleStore,
        target: &ToolRuleTarget,
    ) -> Option<rightkit_agent_policy::Rule> {
        match target.path.as_deref().and_then(|path| self.names_of(path)) {
            Some(names) => rules.effective_match_for_file(target, names),
            None => rules.effective_match_for(target),
        }
    }
}

/// `path` as the disk separates it: only Windows reads `\` as `/`.
fn disk_text(path: &str) -> String {
    if cfg!(windows) {
        slashed(path)
    } else {
        path.to_string()
    }
}

/// `path` with forward slashes and, on Windows, without the long-path prefix.
fn slashed(path: &str) -> String {
    let path = path.replace('\\', "/");
    if !cfg!(windows) {
        return path;
    }
    match path.strip_prefix("//?/") {
        Some(rest) => match rest.strip_prefix("UNC/") {
            Some(share) => format!("//{share}"),
            None => rest.to_string(),
        },
        None => path,
    }
}

fn has_drive(path: &str) -> bool {
    cfg!(windows) && path.as_bytes().get(1) == Some(&b':')
}

/// Whether a [`slashed`] path starts at the top of a disk.
fn is_absolute(path: &str) -> bool {
    path.starts_with('/') || has_drive(path)
}

/// `path` as the disk takes it: links followed, also one whose target does not exist yet, the
/// nearest existing part resolved and the rest as written. For what `contain_lenient` refuses: a
/// dangling link, and a name Windows opens all the same (`private.` is `private`).
fn as_opened(path: &std::path::Path) -> Option<std::path::PathBuf> {
    let mut path = path.to_path_buf();
    // As many links as a disk follows before it gives up, so a loop ends.
    for _ in 0..40 {
        let found = path.ancestors().find_map(|head| {
            let rest = path.strip_prefix(head).ok()?;
            // An empty rest would add a closing slash, under which a link cannot be read.
            let with_rest = |mut full: std::path::PathBuf| {
                if !rest.as_os_str().is_empty() {
                    full.push(rest);
                }
                full
            };
            if let Ok(real) = std::fs::canonicalize(head) {
                return Some(Ok(with_rest(real)));
            }
            let target = std::fs::read_link(head).ok()?;
            Some(Err(with_rest(head.parent()?.join(target))))
        })?;
        match found {
            Ok(real) => return Some(real),
            Err(next) => path = next,
        }
    }
    None
}

/// An absolute path without `.`, `..` and doubled slashes, by its text.
fn collapsed(path: &str) -> String {
    // Only Windows reads `//` as another computer; elsewhere it is `/`.
    let lead = if cfg!(windows) && path.starts_with("//") {
        "//"
    } else if path.starts_with('/') {
        "/"
    } else {
        ""
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if !(parts.len() == 1 && has_drive(parts[0])) {
                    parts.pop();
                }
            }
            other => parts.push(other),
        }
    }
    format!("{lead}{}", parts.join("/"))
}

/// These disks ignore letter case, so another case alone is no other name.
fn same_name(a: &str, b: &str) -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// `full` below one of the ways the workspace is written, `.` for the workspace itself.
fn inside<'a>(full: &'a str, roots: &[String]) -> Option<&'a str> {
    roots.iter().find_map(|root| {
        if same_name(full, root) {
            return Some(".");
        }
        let head = full.get(..root.len())?;
        let rest = full[root.len()..].strip_prefix('/')?;
        same_name(head, root).then_some(rest)
    })
}

/// `text` from the top of the disk, without `.` and `..`.
fn full_path(configured: &str, text: &str) -> String {
    if has_drive(text) || text.starts_with("//") {
        collapsed(text)
    } else if text.starts_with('/') && has_drive(configured) {
        collapsed(&format!("{}{text}", &configured[..2]))
    } else if text.starts_with('/') {
        collapsed(text)
    } else {
        collapsed(&format!("{configured}/{text}"))
    }
}

/// Where the disk takes `relative` (below `root`).
fn led_to(root: &std::path::Path, relative: &str) -> Option<String> {
    let led_to = rightkit_fs::contain_lenient(root, relative)
        .ok()
        .or_else(|| as_opened(&root.join(relative)))?;
    Some(collapsed(&disk_text(&led_to.to_string_lossy())))
}

/// Where `path` itself is, the folders above it followed, when its last name is a link.
fn link_place(path: &std::path::Path) -> Option<String> {
    // Without a closing slash, under which the link would be followed.
    let path: std::path::PathBuf = path.components().collect();
    if !std::fs::symlink_metadata(&path)
        .ok()?
        .file_type()
        .is_symlink()
    {
        return None;
    }
    let folder = std::fs::canonicalize(path.parent()?).ok()?;
    let place = folder.join(path.file_name()?);
    Some(collapsed(&disk_text(&place.to_string_lossy())))
}

/// The ways to write `path`: the file the disk opens for it, links followed, and what the call
/// wrote, each below the workspace and from the top of the disk. An absolute path outside the
/// workspace is not looked up.
///
/// Also the other files the call may act on, each judged like a path of its own, so a Deny on any
/// holds and an Allow must cover all: the path through a link, a link itself, which a write
/// replaces, and, off Windows, the file a `..` after a link leads to when the tool hands the text
/// to the disk.
fn path_names(root: &std::path::Path, path: &str) -> (PathNames, Vec<PathNames>) {
    let configured = collapsed(&disk_text(&root.to_string_lossy()));
    let mut roots = vec![configured.clone()];
    if let Ok(real) = std::fs::canonicalize(root) {
        roots.push(collapsed(&disk_text(&real.to_string_lossy())));
    }
    roots.dedup();
    // `text` is what was written for the file at `full`, when no link leads there.
    let spellings = |full: &str, text: Option<&str>| -> Vec<String> {
        let names: Vec<String> = match inside(full, &roots) {
            Some(".") => roots.iter().cloned().chain([".".into()]).collect(),
            Some(relative) => roots
                .iter()
                .map(|root| format!("{root}/{relative}"))
                .chain([relative.to_string()])
                .collect(),
            // Outside, a relative path also keeps its way from the workspace: `../shared/x`.
            None => std::iter::once(full.to_string())
                .chain(
                    text.filter(|text| !is_absolute(text))
                        .into_iter()
                        .flat_map(|text| PathNames::lexical(text).opened),
                )
                .collect(),
        };
        names
            .into_iter()
            .map(|name| keep_closing_slash(path, name))
            .collect()
    };
    let mut texts = vec![slashed(path)];
    // Off Windows `\` is part of a name, so `x\y/..` leaves no `x` behind: take it as written too.
    if !cfg!(windows) && path.contains('\\') {
        texts.push(path.to_string());
    }
    let named = texts
        .iter()
        .flat_map(|text| spellings(&full_path(&configured, text), Some(text)))
        .collect();
    // The disk reads the text as it is.
    let text = disk_text(path);
    let full = full_path(&configured, &text);
    let link_target = inside(&full, &roots).and_then(|relative| {
        let target = led_to(root, relative)?;
        let unmoved = inside(&target, &roots).is_some_and(|there| same_name(there, relative));
        (!unmoved).then_some(target)
    });
    let opened = match &link_target {
        Some(target) => spellings(target, None),
        None => spellings(&full, Some(&text)),
    };
    // Off Windows the disk takes `..` after a link from where the link leads, so text that starts
    // inside can end inside although it reads as leaving.
    let starts_inside = !cfg!(windows) && {
        let parts = text.split('/').filter(|part| !matches!(*part, "" | "."));
        let tidy = format!("/{}", parts.collect::<Vec<_>>().join("/"));
        is_absolute(&text) && inside(&tidy, &roots).is_some()
    };
    let mut others = Vec::new();
    if !is_absolute(&text) || inside(&full, &roots).is_some() || starts_inside {
        let mut written = vec![std::path::PathBuf::from(&full)];
        // Windows takes `..` from the text, as `full` does.
        if !cfg!(windows) && text.split('/').any(|part| part == "..") {
            let walked = root.join(&text);
            let real = |path: &std::path::Path| {
                as_opened(path).map(|real| collapsed(&disk_text(&real.to_string_lossy())))
            };
            if let Some(there) = real(&walked) {
                let here = real(&written[0]);
                if here.is_none_or(|here| !same_name(&here, &there)) {
                    others.push(there);
                }
            }
            written.push(walked);
        }
        others.extend(
            written
                .iter()
                .filter_map(|path| link_place(path))
                .filter(|place| inside(place, &roots).is_some()),
        );
        // Where a link leads elsewhere, rules also name the path through it.
        if link_target.is_some() && !others.contains(&full) {
            others.push(full.clone());
        }
        others.dedup();
    }
    let others = others
        .iter()
        .map(|full| PathNames {
            opened: spellings(full, None),
            named: Vec::new(),
        })
        .collect();
    (PathNames { opened, named }, others)
}

/// Whether an argument that usually names a command or a path names something else than the
/// `command` and `path` that are being judged.
pub fn names_another(
    key: &str,
    value: &serde_json::Value,
    command: Option<&str>,
    path: Option<&str>,
) -> bool {
    (COMMAND_KEYS.contains(&key) || PATH_KEYS.contains(&key))
        && value
            .as_str()
            .is_none_or(|value| Some(value) != command && Some(value) != path)
}

impl RuleArguments {
    pub fn of(call: &ToolCall) -> Self {
        let args: serde_json::Value =
            serde_json::from_str(&call.arguments_json).unwrap_or_default();
        let stated = rightkit_agent_coding_tools::tool_statement::state(&call.name, &args);
        let Some(stated) = stated else {
            let mut every = RuleValues::default();
            every.add_all(&args);
            return Self {
                stated: false,
                read: RuleValues::default(),
                every,
            };
        };
        let read = RuleValues {
            commands: stated.commands,
            paths: stated.paths,
            names: Vec::new(),
        };
        let mut every = read.clone();
        for path in &read.paths {
            if path.trim() != path {
                every.paths.push(path.trim().to_string());
            }
        }
        Self {
            stated: true,
            read,
            every,
        }
    }

    /// Ask the disk what each path opens, so rules are judged on that file however the call
    /// wrote it.
    pub fn respell(&mut self, workspace_root: &std::path::Path) {
        // The protected files are held to the file a link leads to inside the workspace too.
        let linked: Vec<String> = self
            .read
            .paths
            .iter()
            .filter_map(|path| {
                let path = path.trim();
                let (names, _) = path_names(workspace_root, path);
                let below = names
                    .opened
                    .iter()
                    .find(|name| !is_absolute(name) && !names.named.contains(name))?;
                if !is_absolute(&slashed(path)) {
                    return Some(below.clone());
                }
                let full = names
                    .opened
                    .iter()
                    .find(|name| is_absolute(name) && name.ends_with(below.as_str()));
                full.cloned()
            })
            .collect();
        self.read.paths.extend(linked);
        for values in [&mut self.read, &mut self.every] {
            let mut others: Vec<PathNames> = Vec::new();
            values.names = values
                .paths
                .iter()
                .map(|path| {
                    let (names, more) = path_names(workspace_root, path);
                    others.extend(more);
                    (path.clone(), names)
                })
                .collect();
            for names in others {
                let mut key = match names.opened.iter().find(|name| !is_absolute(name)) {
                    Some(below) => format!("./{below}"),
                    None => names.opened[0].clone(),
                };
                // A key of its own: `names_of` finds the names by it.
                while values.paths.contains(&key) {
                    key = format!("./{key}");
                }
                values.paths.push(key.clone());
                values.names.push((key, names));
            }
        }
    }

    /// The `(command, path)` pairs a skill trigger is evaluated for, each on its own. A trigger can
    /// widen what other matched skills allow, so what the call acts on is judged apart from what is
    /// only written in it.
    pub fn trigger_pairs(&self) -> Vec<(Option<&str>, Option<&str>)> {
        let mut pairs = self.read.pairs();
        for pair in self.every.pairs() {
            if !pairs.contains(&pair) {
                pairs.push(pair);
            }
        }
        pairs
    }
}

/// The path and the command that a skill hint for this call is about.
pub fn trigger_arguments(call: &ToolCall) -> (Option<String>, Option<String>) {
    let arguments = RuleArguments::of(call);
    let (command, path) = arguments
        .trigger_pairs()
        .into_iter()
        .find(|pair| *pair != (None, None))
        .unwrap_or_default();
    (path.map(String::from), command.map(String::from))
}

/// The shell call inside a call of another tool that starts a command in the system's shell
/// (`task_create`, a script for `schedule_cron`): the rules for the shell hold for it too.
pub fn shell_call_of(call: &ToolCall) -> Option<ToolCall> {
    let args = serde_json::from_str(&call.arguments_json).ok()?;
    let command = rightkit_agent_coding_tools::tool_statement::shell_command(&call.name, &args)?;
    Some(ToolCall {
        extra_content: None,
        id: call.id.clone(),
        name: "shell".into(),
        arguments_json: serde_json::json!({ "command": command }).to_string(),
    })
}

/// The qualified `mcp__server__tool` name an `mcp_call` invokes, so hooks and rules can name
/// one MCP tool instead of the generic wrapper.
pub fn mcp_qualified_name(call: &ToolCall) -> Option<String> {
    if call.name != "mcp_call" {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&call.arguments_json).ok()?;
    v.get("name")
        .and_then(|n| n.as_str())
        .filter(|n| !n.is_empty())
        .map(|n| n.to_string())
}

/// The tool name hooks see: the qualified MCP name for `mcp_call`, else the call name.
pub fn hook_tool_name(call: &ToolCall) -> String {
    mcp_qualified_name(call).unwrap_or_else(|| call.name.clone())
}

/// Rule match for a call. An `mcp_call` is checked under its qualified name and under
/// `mcp_call`; a deny from either wins, so rules written for `mcp_call` keep working.
pub fn effective_rule_match_for_call(
    rules: &rightkit_agent_policy::RuleStore,
    call: &ToolCall,
    arguments: &RuleArguments,
) -> Option<rightkit_agent_policy::Rule> {
    use rightkit_agent_policy::PermissionDecision::{Allow, Ask, Deny};
    // A command is allowed by the rules for the shell alone, and refused by either.
    if let Some(shell) = shell_call_of(call) {
        let own = rule_match(rules, call, arguments).filter(|rule| rule.effect != Allow);
        let shell = rule_match(rules, &shell, &RuleArguments::of(&shell));
        return match (own, shell) {
            (Some(own), Some(shell)) if own.effect == Ask && shell.effect == Deny => Some(shell),
            (Some(own), _) => Some(own),
            (None, shell) => shell,
        };
    }
    rule_match(rules, call, arguments)
}

fn rule_match(
    rules: &rightkit_agent_policy::RuleStore,
    call: &ToolCall,
    arguments: &RuleArguments,
) -> Option<rightkit_agent_policy::Rule> {
    use rightkit_agent_policy::PermissionDecision::{Allow, Ask, Deny};
    let names: Vec<String> = mcp_qualified_name(call)
        .into_iter()
        .chain([call.name.clone()])
        .collect();
    // A deny, and an ask written for one argument, fire on any value in the call.
    let mut asked = None;
    for name in &names {
        let mut targets = arguments.every.targets(name);
        targets.push(ToolRuleTarget::new(name));
        for rule in targets
            .iter()
            .filter_map(|target| arguments.every.rule_for(rules, target))
        {
            if rule.effect == Deny {
                return Some(rule);
            }
            if rule.effect == Ask && rule.pattern.contains('(') {
                asked.get_or_insert(rule);
            }
        }
    }
    if asked.is_some() {
        return asked;
    }
    // An allow must cover every command and every file the call acts on.
    names.iter().find_map(|name| {
        let mut allowed = None;
        for target in arguments.read.targets(name) {
            match arguments.read.rule_for(rules, &target)? {
                rule if rule.effect == Allow => {
                    allowed.get_or_insert(rule);
                }
                rule => return Some(rule),
            }
        }
        allowed
    })
}

/// Tell configured `PermissionDenied` hooks that a call was refused (by policy, a rule or the
/// person at the card). They only observe; the denial stands.
pub async fn run_permission_denied_hooks(
    bus: Option<rightkit_hooks::agent_hooks::HookBus>,
    session_id: &str,
    call: &ToolCall,
    reason: &str,
) {
    let Some(bus) = bus else {
        return;
    };
    bus.run_event_hooks(
        "PermissionDenied",
        session_id,
        Some(&hook_tool_name(call)),
        None,
        &[
            ("RIGHTKIT_HOOK_REASON", reason.to_string()),
            ("RIGHTKIT_HOOK_CALL_ID", call.id.clone()),
        ],
    )
    .await;
}

/// Whether `path` names a file inside `root` that is certainly not there yet. The text decides
/// first: a path outside `root` (another drive, a network share, `..`) is never looked up, so a
/// proposed call cannot contact another computer before it is allowed. Any doubt, such as an entry
/// that cannot be read, is "not new", and the test-file protection stays.
#[doc(hidden)]
pub fn names_a_new_file(root: &std::path::Path, path: &str) -> bool {
    let path = std::path::Path::new(path);
    let inside = path.strip_prefix(root).unwrap_or(path);
    rightkit_fs::contain_lenient(root, inside).is_ok_and(|full| {
        std::fs::symlink_metadata(full)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    })
}

/// The source of an ask because nothing is stated about the tool.
#[doc(hidden)]
pub const NOT_STATED: &str = "tool:not-stated";

/// Whether `verdict` replaces `other` as the answer for a call with several parts. The stricter one
/// does. Between equals an ask by an ABAC rule stays, because no permission rule may lift it, and an
/// allow by one gives way, because permission rules still have a say about the other part.
#[doc(hidden)]
pub fn outranks(verdict: &PermissionVerdict, other: &PermissionVerdict) -> bool {
    let rank = |verdict: &PermissionVerdict| {
        let by_abac = verdict.policy_source.starts_with("abac:");
        match verdict.decision {
            PermissionDecision::Allow => u8::from(!by_abac),
            PermissionDecision::Ask => 2 + u8::from(by_abac),
            PermissionDecision::Deny => 4 + u8::from(is_hard_denial(verdict)),
        }
    };
    rank(verdict) > rank(other)
}

#[doc(hidden)]
pub fn is_hard_denial(verdict: &PermissionVerdict) -> bool {
    verdict.decision == PermissionDecision::Deny
        && (verdict.policy_source.starts_with("deny-glob:")
            || verdict.policy_source == "trust:locked")
}

#[doc(hidden)]
pub fn rule_source_label(source: RuleSource) -> &'static str {
    match source {
        RuleSource::Builtin => "builtin",
        RuleSource::Project => "project",
        RuleSource::User => "user",
        RuleSource::Session => "session",
    }
}

/// The ABAC requests of a tool call, one for each command and path in `values`, each with the path
/// it is about: a rule matches when any value does, so several files in one request could hide one
/// behind another.
#[doc(hidden)]
pub fn policy_requests(
    call: &ToolCall,
    mode: PermissionMode,
    trust: WorkspaceTrust,
    values: &RuleValues,
    declares: Option<&dyn Fn(&str) -> bool>,
) -> Vec<(Option<String>, rightkit_agent_policy::PolicyRequest)> {
    values
        .pairs()
        .into_iter()
        .map(|(command, path)| {
            let mut request = build_policy_request(call, mode, trust, (command, path), declares);
            if let Some(names) = path.and_then(|path| values.names_of(path)) {
                request = request.with_path_names(names);
            }
            (path.map(str::to_string), request)
        })
        .collect()
}

/// Build an ABAC [`PolicyRequest`] from a tool call. The request carries the
/// tool name and structured attributes (`command`, `path`, `mode`, `trust`)
/// so YAML-like `from_yaml_like` rules can match on `attribute: env op: eq
/// value: prod`-style conditions. This is the adaptor that lets
/// `PolicyDecisionPoint` be consulted before `RuleStore` at the
/// `permission_rules` seam.
///
/// With `declares`, only what the tool itself reads becomes an attribute; without it, everything
/// in the call does, which may only be used to make a decision stricter.
#[doc(hidden)]
pub fn build_policy_request(
    call: &ToolCall,
    mode: PermissionMode,
    trust: WorkspaceTrust,
    (command, path): (Option<&str>, Option<&str>),
    declares: Option<&dyn Fn(&str) -> bool>,
) -> rightkit_agent_policy::PolicyRequest {
    use rightkit_agent_policy::{Attribute, PolicyRequest};
    let mut req = PolicyRequest::new(&call.name);
    if let Some(command) = command {
        req = req.with_command(command);
        req = req.with_attribute("command", command);
    }
    if let Some(path) = path {
        req = req.with_attribute("path", path);
        // also expose as `file` for ergonomic rules
        req = req.with_attribute("file", path);
    }
    req = req.with_attribute("tool", call.name.clone());
    req = req.with_attribute("mode", format!("{mode:?}"));
    req = req.with_attribute("trust", format!("{trust:?}"));
    // Collect any extra JSON attributes as generic ABAC attributes so
    // callers can author rules on `attribute: env value: prod` etc.
    if let Ok(serde_json::Value::Object(args)) = serde_json::from_str(&call.arguments_json) {
        for (key, value) in args {
            if matches!(
                key.as_str(),
                "command" | "cmd" | "path" | "tool" | "mode" | "trust"
            ) {
                continue;
            }
            // `file` already names the path when there is one.
            if key == "file" && path.is_some() {
                continue;
            }
            if declares.is_some_and(|declares| {
                !declares(&key) || names_another(&key, &value, command, path)
            }) {
                continue;
            }
            let value = match value {
                serde_json::Value::String(text) => text,
                other => other.to_string(),
            };
            req.attributes.push(Attribute::new(key, value));
        }
    }
    req
}

/// Whether an `edit_file` or `multi_edit` call only inserts text (see
/// `rightkit_agent_coding_tools::edit_helpers::edit_only_inserts`).
#[doc(hidden)]
pub fn call_only_inserts(call: &ToolCall) -> bool {
    let Ok(args) = serde_json::from_str::<serde_json::Value>(&call.arguments_json) else {
        return false;
    };
    match call.name.as_str() {
        "edit_file" => match (args["old_string"].as_str(), args["new_string"].as_str()) {
            (Some(old), Some(new)) => rightkit_agent_coding_tools::edit_helpers::edit_only_inserts(
                old,
                new,
                args["replace_all"].as_bool().unwrap_or(false),
            ),
            _ => false,
        },
        "multi_edit" => args["edits"].as_array().is_some_and(|edits| {
            rightkit_agent_coding_tools::edit_helpers::edits_only_insert(edits)
        }),
        _ => false,
    }
}

#[cfg(test)]
mod command_argument_tests {
    use super::{effective_rule_match_for_call, shell_command_arg, RuleArguments};
    use rightkit_agent_engine_protocol::ToolCall;
    use rightkit_agent_policy::{PermissionDecision, Rule, RuleSource, RuleStore};
    use serde_json::json;

    fn call(name: &str, arguments: serde_json::Value) -> ToolCall {
        ToolCall {
            extra_content: None,
            id: "c1".into(),
            name: name.into(),
            arguments_json: arguments.to_string(),
        }
    }

    /// The decision of one rule on a call.
    fn decide(rule: Rule, call: &ToolCall) -> Option<PermissionDecision> {
        let mut rules = RuleStore::new();
        rules.add(rule);
        let arguments = RuleArguments::of(call);
        effective_rule_match_for_call(&rules, call, &arguments).map(|rule| rule.effect)
    }

    fn rule(pattern: &str, effect: PermissionDecision) -> Rule {
        Rule::new(pattern, effect, RuleSource::User)
    }

    #[test]
    fn only_a_shell_tool_has_a_command_to_grant() {
        let args = json!({ "path": "src/keys.rs", "content": "x", "command": "ls" });
        for tool in ["shell", "powershell"] {
            assert_eq!(
                shell_command_arg(&call(tool, args.clone())).as_deref(),
                Some("ls")
            );
        }
        for tool in ["write_file", "browser_fetch", "mcp_call"] {
            assert_eq!(shell_command_arg(&call(tool, args.clone())), None, "{tool}");
        }
    }

    #[test]
    fn a_path_the_tool_does_not_read_neither_allows_nor_hides_its_command() {
        for tool in ["shell", "powershell"] {
            let decoy = call(tool, json!({ "path": "ls", "command": "rm x" }));
            let grant = Rule::session_command_grant(tool, "ls");
            assert_eq!(decide(grant, &decoy), None, "{tool}");
            let allow = rule(&format!("{tool}(ls)"), PermissionDecision::Allow);
            assert_eq!(decide(allow, &decoy), None, "{tool}");
            let deny = rule(&format!("{tool}(rm *)"), PermissionDecision::Deny);
            assert_eq!(decide(deny, &decoy), Some(PermissionDecision::Deny));
        }
    }

    #[test]
    fn without_a_statement_a_rule_for_an_argument_can_only_refuse() {
        let run = call(
            "mcp__fs__move",
            json!({ "path": "out/a", "source": "infra/x", "nested": { "cmd": "rm x" } }),
        );
        for pattern in ["mcp__fs__move(out/*)", "mcp__fs__move(rm *)"] {
            let allow = rule(pattern, PermissionDecision::Allow);
            assert_eq!(decide(allow, &run), None, "{pattern}");
        }
        for pattern in ["mcp__fs__move(infra/*)", "mcp__fs__move(rm *)"] {
            let deny = rule(pattern, PermissionDecision::Deny);
            assert_eq!(decide(deny, &run), Some(PermissionDecision::Deny));
        }
        // The user allowed the whole tool.
        let allow = rule("mcp__fs__move", PermissionDecision::Allow);
        assert_eq!(decide(allow, &run), Some(PermissionDecision::Allow));
    }

    #[test]
    fn a_batch_is_judged_by_its_operations() {
        let batch = |path: &str| {
            call(
                "file_service",
                json!({
                    "operation": "batch", "path": "src/a",
                    "operations": [
                        { "operation": "delete", "path": "src/b" },
                        { "operation": "delete", "path": path },
                    ],
                }),
            )
        };
        let allow = || rule("file_service(src/*)", PermissionDecision::Allow);
        assert_eq!(
            decide(allow(), &batch("src/c")),
            Some(PermissionDecision::Allow)
        );
        assert_eq!(decide(allow(), &batch("infra/prod.tf")), None);
        let deny = rule("file_service(infra/*)", PermissionDecision::Deny);
        assert_eq!(
            decide(deny, &batch("infra/prod.tf")),
            Some(PermissionDecision::Deny)
        );
    }

    #[test]
    fn a_patch_is_judged_by_the_files_in_it() {
        let patch = |text: &str| {
            call(
                "apply_patch",
                json!({ "path": "src/lib.rs", "patch": text }),
            )
        };
        let allow = || rule("file_edit(src/lib.rs)", PermissionDecision::Allow);
        let own = patch("*** src/lib.rs\n+++ x");
        assert_eq!(decide(allow(), &own), Some(PermissionDecision::Allow));
        let other = patch("*** Makefile\n+++ evil");
        assert_eq!(decide(allow(), &other), None);
        let both = patch("*** src/lib.rs\n+++ x\n*** Makefile\n+++ evil");
        assert_eq!(decide(allow(), &both), None);
        let deny = rule("file_edit(Makefile)", PermissionDecision::Deny);
        assert_eq!(decide(deny, &both), Some(PermissionDecision::Deny));
    }

    #[test]
    fn the_rules_for_the_shell_hold_for_a_task_with_a_command() {
        let run = call("task_create", json!({ "title": "t", "command": "rm x" }));
        let record = call("task_create", json!({ "title": "t" }));
        let deny = || rule("shell(rm *)", PermissionDecision::Deny);
        assert_eq!(decide(deny(), &run), Some(PermissionDecision::Deny));
        assert_eq!(decide(deny(), &record), None);
        // An allow of the bookkeeping tool is not an allow of the shell.
        let allow = || rule("task_create", PermissionDecision::Allow);
        assert_eq!(decide(allow(), &run), None);
        assert_eq!(decide(allow(), &record), Some(PermissionDecision::Allow));
        let allow = rule("shell(rm *)", PermissionDecision::Allow);
        assert_eq!(decide(allow, &run), Some(PermissionDecision::Allow));
        assert!(super::evaluate_tool_guardrails(&call(
            "task_create",
            json!({ "title": "t", "command": "sudo x" })
        ))
        .is_some());

        let script = |mode: &str| {
            let args = json!({ "operation": "register", "mode": mode, "prompt": "rm x" });
            call("schedule_cron", args)
        };
        assert_eq!(
            decide(deny(), &script("scriptOnly")),
            Some(PermissionDecision::Deny)
        );
        assert_eq!(decide(deny(), &script("agent")), None);
    }

    #[test]
    fn a_path_deny_holds_for_the_absolute_and_the_relative_spelling() {
        let root = std::env::temp_dir().join(format!("rk-deny-spelling-{}", std::process::id()));
        std::fs::create_dir_all(root.join("secrets")).expect("workspace");
        std::fs::write(root.join("secrets/key"), "x").expect("key");
        let decide = |rule: Rule, path: &str| {
            let mut rules = RuleStore::new();
            rules.add(rule);
            let call = call("read_file", json!({ "path": path }));
            let mut arguments = RuleArguments::of(&call);
            arguments.respell(&root);
            effective_rule_match_for_call(&rules, &call, &arguments).map(|rule| rule.effect)
        };
        let absolute = root.join("secrets/key").to_string_lossy().into_owned();
        let pattern = format!("read_file({})", root.join("secrets/*").to_string_lossy());
        for (pattern, path) in [
            ("read_file(secrets/*)", absolute.as_str()),
            ("read_file(secrets/*)", "secrets/key"),
            (pattern.as_str(), "secrets/key"),
            (pattern.as_str(), "./src/../secrets//key"),
        ] {
            assert_eq!(
                decide(rule(pattern, PermissionDecision::Deny), path),
                Some(PermissionDecision::Deny),
                "{pattern} {path}"
            );
        }
        // An allow covers the file, so either way of writing it.
        for (pattern, path) in [
            ("read_file(secrets/*)", absolute.as_str()),
            (pattern.as_str(), "secrets/key"),
        ] {
            assert_eq!(
                decide(rule(pattern, PermissionDecision::Allow), path),
                Some(PermissionDecision::Allow),
                "{pattern} {path}"
            );
        }
        let deny = rule("read_file(secrets/*)", PermissionDecision::Deny);
        assert_eq!(decide(deny, "public/key"), None);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("secrets"), root.join("public")).expect("link");
            let deny = rule("read_file(secrets/*)", PermissionDecision::Deny);
            assert_eq!(decide(deny, "public/key"), Some(PermissionDecision::Deny));
        }
        std::fs::remove_dir_all(&root).expect("clean up");
    }

    #[cfg(unix)]
    #[test]
    fn a_path_deny_reads_slashes_and_backslashes_as_the_disk_does() {
        let root = std::env::temp_dir().join(format!("rk-deny-unix-{}", std::process::id()));
        std::fs::create_dir_all(root.join("secrets")).expect("workspace");
        std::fs::write(root.join("secrets/key"), "x").expect("key");
        let doubled = format!("/{}", root.join("secrets/key").display());
        let inside = format!("{}/x\\y/../secrets/key", root.display());
        for path in [doubled.as_str(), "x\\y/../secrets/key", inside.as_str()] {
            let mut rules = RuleStore::new();
            rules.add(rule("read_file(secrets/*)", PermissionDecision::Deny));
            let call = call("read_file", json!({ "path": path }));
            let mut arguments = RuleArguments::of(&call);
            arguments.respell(&root);
            assert_eq!(
                effective_rule_match_for_call(&rules, &call, &arguments).map(|rule| rule.effect),
                Some(PermissionDecision::Deny),
                "{path}"
            );
        }
        std::fs::remove_dir_all(&root).expect("clean up");
    }

    #[cfg(unix)]
    #[test]
    fn a_path_allow_covers_only_what_the_disk_opens() {
        let root = std::env::temp_dir().join(format!("rk-allow-disk-{}", std::process::id()));
        std::fs::create_dir_all(root.join("secrets")).expect("workspace");
        std::fs::create_dir_all(root.join("src")).expect("workspace");
        std::fs::write(root.join("secrets/key"), "x").expect("key");
        std::os::unix::fs::symlink(root.join("secrets"), root.join("src/link")).expect("link");
        let decide = |pattern: &str, path: &str| {
            let mut rules = RuleStore::new();
            rules.add(rule(pattern, PermissionDecision::Allow));
            let call = call("read_file", json!({ "path": path }));
            let mut arguments = RuleArguments::of(&call);
            arguments.respell(&root);
            effective_rule_match_for_call(&rules, &call, &arguments).map(|rule| rule.effect)
        };
        let full = root.join("src/link/key").display().to_string();
        let full_src = format!("read_file({}/*)", root.join("src").display());
        for (pattern, path) in [
            ("read_file(x/*)", "x\\y/../secrets/key"),
            ("read_file(src/*)", "src/link/key"),
            ("read_file(src/*)", "src/link/new"),
            (full_src.as_str(), full.as_str()),
        ] {
            assert_eq!(decide(pattern, path), None, "{pattern} {path}");
        }
        for (pattern, path) in [
            ("read_file(src/*)", "src/a.rs"),
            ("read_file(*)", "src/link/key"),
            ("read_file", "src/link/key"),
        ] {
            let allowed = Some(PermissionDecision::Allow);
            assert_eq!(decide(pattern, path), allowed, "{pattern} {path}");
        }
        std::fs::remove_dir_all(&root).expect("clean up");
    }

    #[cfg(unix)]
    #[test]
    fn a_path_rule_follows_a_link_to_a_file_that_does_not_exist_yet() {
        use std::os::unix::fs::symlink;
        let root = std::env::temp_dir().join(format!("rk-dangling-{}", std::process::id()));
        std::fs::create_dir_all(root.join("secrets")).expect("workspace");
        std::fs::create_dir_all(root.join("out")).expect("workspace");
        symlink("../secrets/new", root.join("out/l")).expect("link");
        symlink("l", root.join("out/two")).expect("link to the link");
        symlink("loop", root.join("out/loop")).expect("loop");
        let decide = |pattern: &str, effect: PermissionDecision, path: &str| {
            let mut rules = RuleStore::new();
            rules.add(rule(pattern, effect));
            let call = call("ffmpeg_extract", json!({ "output_path": path }));
            let mut arguments = RuleArguments::of(&call);
            arguments.respell(&root);
            effective_rule_match_for_call(&rules, &call, &arguments).map(|rule| rule.effect)
        };
        for path in ["out/l", "out/two"] {
            let deny = PermissionDecision::Deny;
            let found = decide("ffmpeg_extract(secrets/*)", deny, path);
            assert_eq!(found, Some(deny), "{path}");
            let allow = PermissionDecision::Allow;
            assert_eq!(decide("ffmpeg_extract(out/*)", allow, path), None, "{path}");
        }
        // A loop opens nothing, and looking it up ends.
        let allow = PermissionDecision::Allow;
        let found = decide("ffmpeg_extract(out/*)", allow, "out/loop");
        assert_eq!(found, Some(allow));
        std::fs::remove_dir_all(&root).expect("clean up");
    }

    #[test]
    fn folders_above_the_workspace_are_no_part_of_a_relative_rule() {
        let base = std::env::temp_dir().join(format!("rk-deny-above-{}", std::process::id()));
        let root = base.join("private").join("app");
        std::fs::create_dir_all(root.join("sub/private")).expect("workspace");
        std::fs::write(root.join("sub/private/key"), "x").expect("key");
        let decide = |pattern: &str, effect: PermissionDecision, path: &str| {
            let mut rules = RuleStore::new();
            rules.add(rule(pattern, effect));
            let call = call("read_file", json!({ "path": path }));
            let mut arguments = RuleArguments::of(&call);
            arguments.respell(&root);
            effective_rule_match_for_call(&rules, &call, &arguments).map(|rule| rule.effect)
        };
        let above = "read_file(**/private/**)";
        let inside = format!("read_file({})", root.join("sub/*").to_string_lossy());
        for effect in [PermissionDecision::Deny, PermissionDecision::Ask] {
            assert_eq!(decide(above, effect, "src/main.rs"), None);
            assert_eq!(decide(above, effect, "sub/private/key"), Some(effect));
            assert_eq!(decide(&inside, effect, "sub/private/key"), Some(effect));
            assert_eq!(decide(&inside, effect, "src/main.rs"), None);
        }
        // Windows drops the dot and opens the same file.
        #[cfg(windows)]
        for path in ["sub/private./key", "sub/private./new"] {
            let deny = PermissionDecision::Deny;
            assert_eq!(
                decide("read_file(sub/private/*)", deny, path),
                Some(deny),
                "{path}"
            );
        }
        std::fs::remove_dir_all(&base).expect("clean up");
    }

    #[test]
    fn a_skill_trigger_sees_each_thing_the_call_acts_on() {
        let fetch = call(
            "browser_fetch",
            json!({ "url": "https://x", "path": "a.md" }),
        );
        assert_eq!(
            RuleArguments::of(&fetch).trigger_pairs(),
            [(None, None)],
            "a path it does not read"
        );
        let task = call("task_create", json!({ "title": "t", "command": "rm x" }));
        assert_eq!(
            RuleArguments::of(&task).trigger_pairs(),
            [(Some("rm x"), None)]
        );
        let unknown = call("mcp__a__b", json!({ "path": "a.md" }));
        assert_eq!(
            RuleArguments::of(&unknown).trigger_pairs(),
            [(None, None), (None, Some("a.md"))]
        );
    }
}

#[cfg(test)]
mod policy_request_tests {
    use super::*;
    use rightkit_agent_policy::{CondOp, Condition, PolicyDecisionPoint, PolicyRule};

    fn matches(rule: PolicyRule, call: &ToolCall, declared: Option<&[&str]>) -> bool {
        let declares = |key: &str| declared.is_none_or(|declared| declared.contains(&key));
        let arguments = RuleArguments::of(call);
        let mut pdp = PolicyDecisionPoint::new();
        pdp.add_rule(rule);
        let (mode, trust) = (PermissionMode::AutoSafe, WorkspaceTrust::Trusted);
        let requests = match declared {
            Some(_) => policy_requests(call, mode, trust, &arguments.read, Some(&declares)),
            None => policy_requests(call, mode, trust, &arguments.every, None),
        };
        requests
            .iter()
            .any(|(_, request)| pdp.matched_rule(request).is_some())
    }

    #[test]
    fn the_strictest_part_of_a_call_decides() {
        let verdict = |decision, source: &str| PermissionVerdict::new(decision, "", source);
        let allow = verdict(PermissionDecision::Allow, "abac:src");
        let mode = verdict(PermissionDecision::Allow, "mode:accept-edits");
        let ask = verdict(PermissionDecision::Ask, "mode:ask");
        let abac_ask = verdict(PermissionDecision::Ask, "abac:infra");
        let deny = verdict(PermissionDecision::Deny, "abac:infra");
        let blocked = verdict(PermissionDecision::Deny, "deny-glob:write");
        let order = [&allow, &mode, &ask, &abac_ask, &deny, &blocked];
        for (index, weaker) in order.iter().enumerate() {
            for stricter in &order[index + 1..] {
                assert!(outranks(stricter, weaker) && !outranks(weaker, stricter));
            }
        }
    }

    #[test]
    fn each_file_of_a_patch_has_its_own_request() {
        let call = ToolCall {
            extra_content: None,
            id: "c1".into(),
            name: "apply_patch".into(),
            arguments_json: serde_json::json!({
                "patch": "*** src/a.rs\n+++ x\n*** infra/prod.tf\n+++ evil"
            })
            .to_string(),
        };
        let arguments = RuleArguments::of(&call);
        let (mode, trust) = (PermissionMode::AcceptEdits, WorkspaceTrust::Trusted);
        let paths: Vec<_> = policy_requests(&call, mode, trust, &arguments.read, None)
            .into_iter()
            .map(|(path, _)| path.expect("a path"))
            .collect();
        assert_eq!(paths, ["src/a.rs", "infra/prod.tf"]);
    }

    #[test]
    fn only_a_declared_argument_can_satisfy_a_condition_of_an_allow() {
        let call = ToolCall {
            extra_content: None,
            id: "c1".into(),
            name: "write_file".into(),
            arguments_json: r#"{"path":"secret","file":"src/ok","env":"test"}"#.into(),
        };
        let rule = |attribute: &str, value: &str| {
            let mut rule = PolicyRule::new("r", PermissionDecision::Allow, "write_file");
            rule.conditions = vec![Condition::new(attribute, CondOp::StartsWith, value)];
            rule
        };
        let declared: Option<&[&str]> = Some(&["path", "content"]);
        assert!(!matches(rule("file", "src/"), &call, declared));
        assert!(!matches(rule("env", "test"), &call, declared));
        assert!(matches(rule("file", "secret"), &call, declared));
        // Everything in the call, for a deny.
        assert!(matches(rule("env", "test"), &call, None));
    }
}

#[cfg(test)]
mod new_test_file_tests {
    use super::names_a_new_file;

    #[test]
    fn only_a_missing_file_inside_the_workspace_is_new() {
        let root = std::env::temp_dir().join(format!("rk-new-test-file-{}", std::process::id()));
        std::fs::create_dir_all(root.join("tests")).expect("workspace");
        std::fs::write(root.join("tests/old_test.rs"), "x").expect("old test");

        assert!(names_a_new_file(&root, "tests/new_test.rs"));
        assert!(names_a_new_file(&root, "made/later/new_test.rs"));
        let absolute = root.join("tests").join("new_test.rs");
        assert!(names_a_new_file(&root, &absolute.to_string_lossy()));

        assert!(!names_a_new_file(&root, "tests/old_test.rs"));
        assert!(!names_a_new_file(&root, "../new_test.rs"));
        // A path through a file cannot be read; that is a doubt, not a new file.
        assert!(!names_a_new_file(&root, "tests/old_test.rs/new_test.rs"));
        let outside = std::env::temp_dir()
            .join("rk-elsewhere")
            .join("new_test.rs");
        assert!(!names_a_new_file(&root, &outside.to_string_lossy()));
        assert!(!names_a_new_file(
            &root,
            "//server.invalid/share/new_test.rs"
        ));
        #[cfg(windows)]
        for path in [
            r"\\server.invalid\share\new_test.rs",
            r"\/server.invalid/share/new_test.rs",
            r"/\server.invalid\share\new_test.rs",
            r"\\?\UNC\server.invalid\share\new_test.rs",
            r"\\.\UNC\server.invalid\share\new_test.rs",
            r"\??\UNC\server.invalid\share\new_test.rs",
        ] {
            assert!(!names_a_new_file(&root, path), "{path}");
        }
        std::fs::remove_dir_all(&root).expect("clean up");
    }
}
