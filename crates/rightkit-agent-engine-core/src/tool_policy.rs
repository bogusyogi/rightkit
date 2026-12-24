//! Tool-call policy helpers used by the session loop.
//!
//! `SessionEngine` owns permission flow and event emission; this module owns the
//! small pure helpers for extracting tool arguments, shell guardrails, and rule
//! targets.

use rightkit_agent_engine_protocol::ToolCall;
use rightkit_agent_policy::{PermissionVerdict, ToolRuleTarget};

pub(crate) fn extract_path_arg(arguments_json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(arguments_json).ok()?;
    v.get("path")
        .and_then(|p| p.as_str())
        .map(|s| s.to_string())
}

pub(crate) fn extract_command_arg(arguments_json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(arguments_json).ok()?;
    v.get("command")
        .or_else(|| v.get("cmd"))
        .and_then(|p| p.as_str())
        .map(|s| s.to_string())
}

/// The command a shell call runs, chosen by the tool's true name. `None` for every other tool: an
/// extra `command` argument on `write_file` is text that tool never reads, so it must not name the
/// call on an approval card or become a session grant. `Bash` is a vendor CLI's name for its shell.
pub(crate) fn shell_command_arg(call: &ToolCall) -> Option<String> {
    extract_command_arg(&call.arguments_json).filter(|_| is_shell_tool(&call.name))
}

fn is_shell_tool(name: &str) -> bool {
    matches!(name, "shell" | "powershell" | "Bash" | "bash")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ToolGuardrailAction {
    Deny,
    RequireApproval,
}

#[derive(Debug, Clone)]
pub(crate) struct ToolGuardrailDecision {
    pub(crate) policy_id: &'static str,
    pub(crate) action: ToolGuardrailAction,
    pub(crate) reason: String,
}

pub(crate) fn pre_tool_approval_reason(
    verdict: &PermissionVerdict,
    guardrail: Option<&ToolGuardrailDecision>,
) -> String {
    if let Some(guardrail) = guardrail {
        format!("{}: {}", guardrail.policy_id, guardrail.reason)
    } else {
        format!("{}: {}", verdict.policy_source, verdict.reason)
    }
}

pub(crate) fn evaluate_tool_guardrails(call: &ToolCall) -> Option<ToolGuardrailDecision> {
    let shell = shell_call_of(call);
    let call = shell.as_ref().unwrap_or(call);
    if !matches!(call.name.as_str(), "shell" | "powershell") {
        return None;
    }

    let command = extract_command_arg(&call.arguments_json)?;
    shell_guardrail_decision(&command)
}

pub(crate) fn shell_guardrail_decision(command: &str) -> Option<ToolGuardrailDecision> {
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
pub(crate) struct RuleArguments {
    /// Whether anything is stated about the tool. Without a statement no argument is known to be
    /// read, so none can satisfy an allow, while each one can still trigger a deny.
    pub(crate) stated: bool,
    /// What the call acts on. An allow must cover every one of these.
    pub(crate) read: RuleValues,
    /// What a deny looks at: `read`, or everything in the call when nothing is stated.
    pub(crate) every: RuleValues,
}

#[derive(Clone, Default)]
pub(crate) struct RuleValues {
    commands: Vec<String>,
    paths: Vec<String>,
    /// `(path, other spelling)`: rules that refuse or ask see these. They are never a path of
    /// their own, so the protected-file globs do not judge the folders above the workspace.
    respelled: Vec<(String, String)>,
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
    pub(crate) fn pairs(&self) -> Vec<(Option<&str>, Option<&str>)> {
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
    /// The absolute spellings are apart, in [`Self::absolute_targets`].
    fn targets(&self, tool: &str) -> Vec<ToolRuleTarget> {
        let target = || ToolRuleTarget::new(tool);
        let mut targets: Vec<ToolRuleTarget> = self
            .commands
            .iter()
            .map(|command| target().with_command(command))
            .chain(self.paths.iter().map(|path| target().with_path(path)))
            .chain(
                self.respelled
                    .iter()
                    .filter(|(_, spelling)| !is_absolute(spelling))
                    .map(|(_, spelling)| target().with_path(spelling)),
            )
            .collect();
        if targets.is_empty() {
            targets.push(target());
        }
        targets
    }

    /// Targets for the absolute spellings, which only a rule for an absolute path may judge.
    fn absolute_targets(&self, tool: &str) -> Vec<ToolRuleTarget> {
        self.respelled
            .iter()
            .filter(|(_, spelling)| is_absolute(spelling))
            .map(|(_, spelling)| ToolRuleTarget::new(tool).with_path(spelling))
            .collect()
    }

    /// The other spellings of `path`.
    pub(crate) fn spellings_of<'a>(&'a self, path: &'a str) -> impl Iterator<Item = &'a str> {
        self.respelled
            .iter()
            .filter(move |(original, _)| original == path)
            .map(|(_, spelling)| spelling.as_str())
    }

    /// The other spellings of `path` that start at the workspace.
    pub(crate) fn relative_spellings_of<'a>(
        &'a self,
        path: &'a str,
    ) -> impl Iterator<Item = &'a str> {
        self.spellings_of(path)
            .filter(|spelling| !is_absolute(spelling))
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

/// `full` below `root`. Letter case is ignored, which can only add a spelling for a deny.
fn below<'a>(full: &'a str, root: &str) -> Option<&'a str> {
    let head = full.get(..root.len())?;
    let rest = full[root.len()..].strip_prefix('/')?;
    head.eq_ignore_ascii_case(root).then_some(rest)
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

/// Where the disk takes `relative` (below `root`), as a path below `real`.
fn led_to(root: &std::path::Path, real: &str, relative: &str) -> Option<String> {
    let led_to = rightkit_fs::contain_lenient(root, relative)
        .ok()
        .or_else(|| as_opened(&root.join(relative)))?;
    let led_to = collapsed(&disk_text(&led_to.to_string_lossy()));
    below(&led_to, real).map(String::from)
}

/// The file a link makes the disk open for `path`, written from the same top as `path`. `None`
/// where no link leads elsewhere inside the workspace.
fn linked_to(root: &std::path::Path, path: &str) -> Option<String> {
    let configured = collapsed(&disk_text(&root.to_string_lossy()));
    let real = std::fs::canonicalize(root).ok()?;
    let real = collapsed(&disk_text(&real.to_string_lossy()));
    let text = disk_text(path);
    let full = full_path(&configured, &text);
    let (top, relative) = [&configured, &real]
        .into_iter()
        .find_map(|top| Some((top, below(&full, top)?)))?;
    let led_to = led_to(root, &real, relative)?;
    // These disks ignore letter case, so another case alone is no other file.
    let case_only =
        cfg!(any(windows, target_os = "macos")) && led_to.eq_ignore_ascii_case(relative);
    if led_to == relative || case_only {
        return None;
    }
    Some(if is_absolute(&text) {
        format!("{top}/{led_to}")
    } else {
        led_to
    })
}

/// The other ways to write `path`: absolute, relative to the workspace, and, where a link inside
/// the workspace leads elsewhere in it, the place it leads to. Nothing outside the workspace is
/// looked up.
fn respellings(root: &std::path::Path, path: &str) -> Vec<String> {
    let configured = collapsed(&disk_text(&root.to_string_lossy()));
    let real = std::fs::canonicalize(root)
        .ok()
        .map(|real| collapsed(&disk_text(&real.to_string_lossy())));
    let mut texts = vec![slashed(path)];
    // Off Windows `\` is part of a name, so `x\y/..` leaves no `x` behind: take it as written too.
    if !cfg!(windows) && path.contains('\\') {
        texts.push(path.to_string());
    }
    let roots: Vec<&str> = std::iter::once(configured.as_str())
        .chain(real.as_deref())
        .collect();
    let mut out = Vec::new();
    for text in texts {
        let full = full_path(&configured, &text);
        out.push(full.clone());
        if let Some(relative) = roots.iter().find_map(|root| below(&full, root)) {
            let mut relatives = vec![relative.to_string()];
            relatives.extend(
                real.as_deref()
                    .and_then(|real| led_to(root, real, relative)),
            );
            for relative in relatives {
                out.extend(roots.iter().map(|root| format!("{root}/{relative}")));
                out.push(relative);
            }
        }
    }
    out.sort();
    out.dedup();
    out.retain(|spelling| spelling != path);
    out
}

/// Whether an argument that usually names a command or a path names something else than the
/// `command` and `path` that are being judged.
pub(crate) fn names_another(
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
    pub(crate) fn of(call: &ToolCall) -> Self {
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
            respelled: Vec::new(),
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

    /// Let a deny written for the absolute or the workspace-relative path find the call. An allow
    /// never matches these spellings; where a link leads elsewhere it must cover that file too.
    pub(crate) fn respell(&mut self, workspace_root: &std::path::Path) {
        for path in &self.every.paths {
            let spellings = respellings(workspace_root, path.trim());
            self.every.respelled.extend(
                spellings
                    .into_iter()
                    .map(|spelling| (path.clone(), spelling)),
            );
        }
        let linked: Vec<String> = self
            .read
            .paths
            .iter()
            .filter_map(|path| linked_to(workspace_root, path.trim()))
            .collect();
        self.read.paths.extend(linked);
    }

    /// The `(command, path)` pairs a skill trigger is evaluated for, each on its own. A trigger can
    /// widen what other matched skills allow, so what the call acts on is judged apart from what is
    /// only written in it.
    pub(crate) fn trigger_pairs(&self) -> Vec<(Option<&str>, Option<&str>)> {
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
pub(crate) fn trigger_arguments(call: &ToolCall) -> (Option<String>, Option<String>) {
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
pub(crate) fn shell_call_of(call: &ToolCall) -> Option<ToolCall> {
    let args = serde_json::from_str(&call.arguments_json).ok()?;
    let command = rightkit_agent_coding_tools::tool_statement::shell_command(&call.name, &args)?;
    Some(ToolCall {
        id: call.id.clone(),
        name: "shell".into(),
        arguments_json: serde_json::json!({ "command": command }).to_string(),
    })
}

/// The qualified `mcp__server__tool` name an `mcp_call` invokes, so hooks and rules can name
/// one MCP tool instead of the generic wrapper.
pub(crate) fn mcp_qualified_name(call: &ToolCall) -> Option<String> {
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
pub(crate) fn hook_tool_name(call: &ToolCall) -> String {
    mcp_qualified_name(call).unwrap_or_else(|| call.name.clone())
}

/// Rule match for a call. An `mcp_call` is checked under its qualified name and under
/// `mcp_call`; a deny from either wins, so rules written for `mcp_call` keep working.
pub(crate) fn effective_rule_match_for_call(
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
        let mut written = arguments.every.targets(name);
        written.push(ToolRuleTarget::new(name));
        let absolute = arguments.every.absolute_targets(name);
        let found = written
            .iter()
            .filter_map(|target| rules.effective_match_for(target))
            .chain(
                absolute
                    .iter()
                    .filter_map(|target| rules.effective_match_for_absolute_spelling(target)),
            );
        for rule in found {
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
            match rules.effective_match_for(&target)? {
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
pub(crate) async fn run_permission_denied_hooks(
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

#[cfg(test)]
mod command_argument_tests {
    use super::{effective_rule_match_for_call, shell_command_arg, RuleArguments};
    use rightkit_agent_engine_protocol::ToolCall;
    use rightkit_agent_policy::{PermissionDecision, Rule, RuleSource, RuleStore};
    use serde_json::json;

    fn call(name: &str, arguments: serde_json::Value) -> ToolCall {
        ToolCall {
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
        for (pattern, path) in [
            ("read_file(secrets/*)", absolute.as_str()),
            (pattern.as_str(), "secrets/key"),
        ] {
            assert_eq!(
                decide(rule(pattern, PermissionDecision::Allow), path),
                None,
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
