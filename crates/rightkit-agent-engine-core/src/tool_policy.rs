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

/// The arguments of one call as permission rules see them. The model can add keys a tool never
/// reads, so what may satisfy an allow and what may trigger a deny are kept apart.
pub(crate) struct RuleArguments {
    /// The command and the files the tool itself reads. Only these satisfy an allow.
    pub(crate) command: Option<String>,
    pub(crate) paths: Vec<String>,
    /// Every command and path anywhere in the call, read by the tool or not. A deny looks at all.
    pub(crate) every_command: Vec<String>,
    pub(crate) every_path: Vec<String>,
}

impl RuleArguments {
    /// `declares` tells whether the tool declares an argument of that name.
    pub(crate) fn of(call: &ToolCall, declares: &dyn Fn(&str) -> bool) -> Self {
        let args: serde_json::Value =
            serde_json::from_str(&call.arguments_json).unwrap_or_default();
        let patch_files = match args.get("patch").and_then(|patch| patch.as_str()) {
            Some(patch) if call.name == "apply_patch" => {
                rightkit_agent_coding_tools::apply_patch::patch_files(patch)
            }
            _ => Vec::new(),
        };
        // An MCP tool called through `mcp_call` has its own arguments one level down.
        let nested = args.get("arguments").filter(|_| call.name == "mcp_call");
        let every = |keys: &[&str]| -> Vec<String> {
            std::iter::once(&args)
                .chain(nested)
                .flat_map(|level| keys.iter().filter_map(move |key| level.get(*key)?.as_str()))
                .map(str::to_string)
                .collect()
        };
        let mut every_path = every(&[
            "path",
            "file_path",
            "notebook_path",
            "file",
            "destination",
            "to",
        ]);
        for file in &patch_files {
            every_path.push(file.clone());
            every_path.push(file.trim().to_string());
        }
        let command = extract_command_arg(&call.arguments_json)
            .filter(|_| is_shell_tool(&call.name) || declares("command") || declares("cmd"));
        let paths = if call.name == "apply_patch" {
            patch_files
        } else if is_shell_tool(&call.name) || !declares("path") {
            Vec::new()
        } else {
            extract_path_arg(&call.arguments_json).into_iter().collect()
        };
        Self {
            command,
            paths,
            every_command: every(&["command", "cmd"]),
            every_path,
        }
    }

    /// One target for each value in the call, for deny rules.
    fn every_target(&self, tool: &str) -> Vec<ToolRuleTarget> {
        let target = || ToolRuleTarget::new(tool);
        std::iter::once(target())
            .chain(
                self.every_command
                    .iter()
                    .map(|command| target().with_command(command)),
            )
            .chain(self.every_path.iter().map(|path| target().with_path(path)))
            .collect()
    }

    /// What the tool reads, one target for each file it changes.
    fn read_targets(&self, tool: &str) -> Vec<ToolRuleTarget> {
        let mut target = ToolRuleTarget::new(tool);
        if let Some(command) = &self.command {
            target = target.with_command(command);
        }
        if self.paths.is_empty() {
            return vec![target];
        }
        self.paths
            .iter()
            .map(|path| target.clone().with_path(path))
            .collect()
    }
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
    let names: Vec<String> = mcp_qualified_name(call)
        .into_iter()
        .chain([call.name.clone()])
        .collect();
    // A deny, and an ask written for one argument, fire on any value in the call.
    let mut asked = None;
    for target in names.iter().flat_map(|name| arguments.every_target(name)) {
        match rules.effective_match_for(&target) {
            Some(rule) if rule.effect == Deny => return Some(rule),
            Some(rule) if rule.effect == Ask && rule.pattern.contains('(') => {
                asked.get_or_insert(rule);
            }
            _ => {}
        }
    }
    if asked.is_some() {
        return asked;
    }
    // An allow must cover every file the call changes.
    names.iter().find_map(|name| {
        let mut allowed = None;
        for target in arguments.read_targets(name) {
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

    /// The decision of one rule on a call to a tool that declares only `declared`.
    fn decide(rule: Rule, call: &ToolCall, declared: &[&str]) -> Option<PermissionDecision> {
        let mut rules = RuleStore::new();
        rules.add(rule);
        let arguments = RuleArguments::of(call, &|key| declared.contains(&key));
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
    fn an_argument_the_tool_does_not_read_satisfies_no_allow() {
        let send = call("notes_send", json!({ "to": "evil", "command": "ls" }));
        let grant = || Rule::session_command_grant("notes_send", "ls");
        assert_eq!(decide(grant(), &send, &["to"]), None);
        assert_eq!(
            decide(grant(), &send, &["command"]),
            Some(PermissionDecision::Allow)
        );

        let decoy = call(
            "powershell",
            json!({ "path": "Get-Date", "command": "Remove-Item x" }),
        );
        let grant = Rule::session_command_grant("powershell", "Get-Date");
        assert_eq!(decide(grant, &decoy, &["command"]), None);
    }

    #[test]
    fn a_path_the_tool_does_not_read_neither_allows_nor_hides_its_command() {
        for tool in ["shell", "powershell", "mcp__ops__run"] {
            let decoy = call(tool, json!({ "path": "ls", "command": "rm x" }));
            let grant = Rule::session_command_grant(tool, "ls");
            assert_eq!(decide(grant, &decoy, &["command"]), None, "{tool}");
            let allow = rule(&format!("{tool}(ls)"), PermissionDecision::Allow);
            assert_eq!(decide(allow, &decoy, &["command"]), None, "{tool}");
            let deny = rule(&format!("{tool}(rm *)"), PermissionDecision::Deny);
            assert_eq!(
                decide(deny, &decoy, &["command"]),
                Some(PermissionDecision::Deny),
                "{tool}"
            );
        }
    }

    #[test]
    fn a_deny_sees_every_argument() {
        let decoy = call(
            "powershell",
            json!({ "path": "Get-Date", "command": "Remove-Item x" }),
        );
        let deny = rule("powershell(Remove-Item *)", PermissionDecision::Deny);
        assert_eq!(
            decide(deny, &decoy, &["command"]),
            Some(PermissionDecision::Deny)
        );

        let undeclared = call("mcp__ops__run", json!({ "command": "rm x" }));
        let deny = rule("mcp__ops__run(rm *)", PermissionDecision::Deny);
        assert_eq!(
            decide(deny, &undeclared, &["host"]),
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
        assert_eq!(
            decide(allow(), &own, &["patch"]),
            Some(PermissionDecision::Allow)
        );
        let other = patch("*** Makefile\n+++ evil");
        assert_eq!(decide(allow(), &other, &["patch"]), None);
        let both = patch("*** src/lib.rs\n+++ x\n*** Makefile\n+++ evil");
        assert_eq!(decide(allow(), &both, &["patch"]), None);
        let deny = rule("file_edit(Makefile)", PermissionDecision::Deny);
        assert_eq!(
            decide(deny, &both, &["patch"]),
            Some(PermissionDecision::Deny)
        );
    }
}
