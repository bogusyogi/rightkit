//! Skill trigger/effect helpers used by the session loop.
//!
//! `SessionEngine` owns when hints, denials, and observations are emitted; this
//! module turns the skills the host reports as triggered into hints, denials and
//! observations. Skill discovery, manifests and trigger evaluation belong to the
//! host and come through [`rightkit_agent_host_traits::SkillCatalog`]; with no
//! catalog installed no skill is ever triggered.

use crate::tool_policy::{mcp_qualified_name, shell_call_of, RuleArguments};
use rightkit_agent_engine_protocol::ToolCall;
use rightkit_agent_host_traits::{skill_catalog, SkillEffects, TriggerContext, TriggeredSkill};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// Most skills hinted or enforced for a single event.
const MAX_TRIGGERED_SKILLS: usize = 5;

pub(crate) struct SkillToolsetCeilingObservation {
    pub(crate) skill: String,
    pub(crate) tool_call_id: String,
    pub(crate) attempted_tool: String,
    pub(crate) allowed_tools: Vec<String>,
    pub(crate) requested_tools_outside_ceiling: Vec<String>,
}

impl SkillToolsetCeilingObservation {
    pub(crate) fn fields(&self) -> HashMap<String, String> {
        HashMap::from([
            ("skill".to_string(), self.skill.clone()),
            ("toolCallId".to_string(), self.tool_call_id.clone()),
            ("attemptedTool".to_string(), self.attempted_tool.clone()),
            ("allowedTools".to_string(), self.allowed_tools.join(",")),
            (
                "requestedToolsOutsideCeiling".to_string(),
                self.requested_tools_outside_ceiling.join(","),
            ),
        ])
    }
}

pub(crate) fn triggered_skill_hint(
    skill_dirs: &[PathBuf],
    workspace_root: &Path,
    role: Option<&str>,
    event: &str,
    enrich: impl FnOnce(&mut TriggerContext),
) -> Option<String> {
    let matched = triggered_skills_for_context(skill_dirs, workspace_root, role, event, enrich);
    if matched.is_empty() {
        return None;
    }

    let mut out = format!(
        "Triggered local skills for {event}. If relevant, call `invoke_skill` with one of these slugs before proceeding:\n"
    );
    for skill in matched {
        let reason = if !skill.trigger.trim().is_empty() {
            format!("trigger: {}", skill.trigger)
        } else {
            format!("path affinity: {}", skill.path_affinity.join(", "))
        };
        out.push_str(&format!(
            "- {}: {} ({reason})\n",
            skill.slug, skill.description
        ));
        if let Some(effects) = skill_effects_summary(&skill.effects) {
            out.push_str(&format!("  effects: {effects}\n"));
        }
    }
    Some(out)
}

fn triggered_skills_for_context(
    skill_dirs: &[PathBuf],
    workspace_root: &Path,
    role: Option<&str>,
    event: &str,
    enrich: impl FnOnce(&mut TriggerContext),
) -> Vec<TriggeredSkill> {
    let mut ctx = TriggerContext::new();
    ctx.set("event", event);
    ctx.set("workspace_root", workspace_root.display().to_string());
    if let Some(role) = role {
        ctx.set("role", role);
    }
    enrich(&mut ctx);

    let Some(catalog) = skill_catalog() else {
        return Vec::new();
    };
    let mut matched = catalog.triggered_skills(skill_dirs, &ctx);
    // The catalog contract orders by slug; sorting here too keeps the first few (and so the
    // effects enforced) the same whichever catalog is installed.
    matched.sort_by(|a, b| a.slug.cmp(&b.slug));
    matched.truncate(MAX_TRIGGERED_SKILLS);
    matched
}

pub(crate) fn skill_effect_denial_for_tool_call(
    skill_dirs: &[PathBuf],
    workspace_root: &Path,
    call: &ToolCall,
) -> Option<String> {
    // What a skill says about the shell holds for the command of another tool too.
    let shell = shell_call_of(call);
    std::iter::once(call).chain(&shell).find_map(|call| {
        triggered_skills_for_tool_call(skill_dirs, workspace_root, call)
            .iter()
            .find_map(|matched| skill_effect_denial_for_matched_skills(matched, call))
    })
}

pub(crate) fn skill_toolset_ceiling_observations(
    skill_dirs: &[PathBuf],
    workspace_root: &Path,
    call: &ToolCall,
    available_tool_names: &HashSet<String>,
) -> Vec<SkillToolsetCeilingObservation> {
    let mut seen = HashSet::new();
    triggered_skills_for_tool_call(skill_dirs, workspace_root, call)
        .into_iter()
        .flatten()
        .filter(|skill| seen.insert(skill.slug.clone()))
        .filter_map(|skill| {
            if skill.effects.allowed_tools.is_empty() {
                return None;
            }
            let mut outside = skill
                .effects
                .allowed_tools
                .iter()
                .filter(|entry| {
                    let entry = entry.trim();
                    !entry.is_empty()
                        && entry != "*"
                        && !available_tool_names
                            .iter()
                            .any(|tool| effect_tool_matches(entry, tool))
                })
                .cloned()
                .collect::<Vec<_>>();
            outside.sort();
            outside.dedup();
            if outside.is_empty() {
                return None;
            }
            Some(SkillToolsetCeilingObservation {
                skill: skill.slug,
                tool_call_id: call.id.clone(),
                attempted_tool: call.name.clone(),
                allowed_tools: skill.effects.allowed_tools,
                requested_tools_outside_ceiling: outside,
            })
        })
        .collect()
}

/// The skills triggered by each file and command of the call, one list for each: a skill that
/// matches one file must not widen what is allowed for another.
fn triggered_skills_for_tool_call(
    skill_dirs: &[PathBuf],
    workspace_root: &Path,
    call: &ToolCall,
) -> Vec<Vec<TriggeredSkill>> {
    RuleArguments::of(call)
        .trigger_pairs()
        .into_iter()
        .map(|(command, path)| {
            triggered_skills_for_context(skill_dirs, workspace_root, None, "PreToolUse", |ctx| {
                ctx.set("tool", &call.name);
                if let Some(path) = path {
                    ctx.set("file_path", path);
                }
                if let Some(command) = command {
                    ctx.set("command", command);
                }
                ctx.trigger_type = Some("tool_call".into());
                ctx.trigger_payload = Some(call.name.clone());
            })
        })
        .collect()
}

fn skill_effect_denial_for_matched_skills(
    matched: &[TriggeredSkill],
    call: &ToolCall,
) -> Option<String> {
    if matched.is_empty() {
        return None;
    }

    for skill in matched {
        for entry in &skill.effects.disallowed_tools {
            if !deny_entry_names_a_tool(entry) {
                tracing::warn!(
                    skill = %skill.slug,
                    entry = %entry,
                    "skill deny entry matches no built-in tool"
                );
            }
        }
    }

    // An `mcp_call` is also denied under the name of the MCP tool it runs.
    let mcp_tool = mcp_qualified_name(call);
    for skill in matched {
        if skill.effects.disallowed_tools.iter().any(|entry| {
            deny_entry_matches(entry, &call.name)
                || mcp_tool
                    .as_deref()
                    .is_some_and(|tool| deny_entry_matches(entry, tool))
        }) {
            return Some(format!(
                "skill effect denied tool '{}': matched skill '{}' disallows it",
                call.name, skill.slug
            ));
        }
    }

    if call.name == "invoke_skill" {
        return None;
    }

    let mut allowed_patterns = Vec::new();
    let mut allowed_skill_slugs = Vec::new();
    for skill in matched {
        if !skill.effects.allowed_tools.is_empty() {
            allowed_skill_slugs.push(skill.slug.clone());
            for tool in &skill.effects.allowed_tools {
                if !allowed_patterns.contains(tool) {
                    allowed_patterns.push(tool.clone());
                }
            }
        }
    }
    if allowed_patterns.is_empty()
        || allowed_patterns
            .iter()
            .any(|pattern| effect_tool_matches(pattern, &call.name))
    {
        return None;
    }

    Some(format!(
        "skill effect denied tool '{}': matched skill{} {} allow only {}",
        call.name,
        if allowed_skill_slugs.len() == 1 {
            ""
        } else {
            "s"
        },
        allowed_skill_slugs.join(","),
        allowed_patterns.join(",")
    ))
}

/// The Claude Code tool names and the host tools each stands for.
const CLAUDE_TOOLS: &[(&str, &[&str])] = &[
    ("Agent", &["spawn_subagent"]),
    ("AskUserQuestion", &["ask_user"]),
    ("Bash", &["shell", "powershell"]),
    ("BashOutput", &["get_shell_output"]),
    ("CronCreate", &["schedule_cron"]),
    ("CronDelete", &["schedule_cron"]),
    ("CronList", &["schedule_cron"]),
    (
        "Edit",
        &[
            "edit_file",
            "multi_edit",
            "apply_patch",
            "undo_edit",
            "file_service",
        ],
    ),
    ("EnterWorktree", &["worktree_enter"]),
    ("ExitPlanMode", &["exit_plan_mode"]),
    ("ExitWorktree", &["worktree_exit"]),
    ("Glob", &["list_files"]),
    ("Grep", &["search"]),
    ("KillBash", &["kill_shell"]),
    ("KillShell", &["kill_shell"]),
    ("ListMcpResourcesTool", &["list_mcp_resources"]),
    ("LS", &["list_files"]),
    ("LSP", &["lsp"]),
    ("MultiEdit", &["multi_edit"]),
    ("NotebookEdit", &["notebook"]),
    ("NotebookRead", &["notebook"]),
    ("PowerShell", &["powershell"]),
    ("Read", &["read_file", "view_image"]),
    ("ReadMcpResourceTool", &["read_mcp_resource"]),
    ("SendMessage", &["send_message"]),
    ("Skill", &["invoke_skill"]),
    ("Sleep", &["sleep"]),
    ("Task", &["spawn_subagent"]),
    ("TaskCreate", &["task_create"]),
    ("TaskGet", &["task_get"]),
    ("TaskList", &["task_list"]),
    ("TaskOutput", &["task_output"]),
    ("TaskStop", &["task_stop"]),
    ("TaskUpdate", &["task_update"]),
    ("TeamCreate", &["team_create"]),
    ("TeamDelete", &["team_delete"]),
    ("TodoWrite", &["todo_write"]),
    ("ToolSearch", &["tool_search"]),
    (
        "WebFetch",
        &["browser_fetch", "web_fetch", "recursive_fetch"],
    ),
    ("WebSearch", &["web_search"]),
    ("Write", &["write_file", "apply_patch", "file_service"]),
];

/// Whether an `allowed-tools` entry admits a tool: `*`, the tool's own name, or a bare Claude Code
/// name for it. An entry with an argument part stays exact, so a limit never widens.
fn effect_tool_matches(pattern: &str, tool: &str) -> bool {
    pattern == "*"
        || pattern == tool
        || CLAUDE_TOOLS.iter().any(|(claude, hosts)| {
            // The one cron tool also schedules, so listing or removing must not open it, and
            // `notebook` also edits cells, so reading must not open it.
            // `file_service` also moves and deletes, so only its own name opens it.
            claude.eq_ignore_ascii_case(pattern)
                && !matches!(*claude, "CronDelete" | "CronList" | "NotebookRead")
                && tool != "file_service"
                && hosts.contains(&tool)
        })
}

/// Whether a `disallowedTools` entry covers a tool. An entry that cannot be matched exactly covers
/// more, never nothing: the argument part of `Bash(rm *)` is not matched here, so the whole tool is
/// denied; `*` stands for any run of characters; a Claude Code name stands for the host tools of
/// its kind; and `mcp__server` is every tool of that server.
fn deny_entry_matches(entry: &str, tool: &str) -> bool {
    let name = match_form(entry.split('(').next().unwrap_or_default().trim());
    let tool = match_form(tool);
    wildcard_matches(&name, &tool)
        // `*chrome-devtools*` also means the cleaned MCP name.
        || (tool.starts_with("mcp__")
            && name.contains('*')
            && wildcard_matches(&name.replace(['-', '.'], "_"), &tool))
        || (name.starts_with("mcp__") && wildcard_matches(&format!("{name}__*"), &tool))
        || CLAUDE_TOOLS.iter().any(|(claude, hosts)| {
            hosts.contains(&tool.as_str()) && wildcard_matches(&name, &claude.to_ascii_lowercase())
        })
}

/// The spelling tool names are compared in: lowercase, and each part of an MCP name cleaned as
/// `rightkit_mcp::sanitize_tool_name` cleans it, with `*` kept.
fn match_form(name: &str) -> String {
    let name = name.to_ascii_lowercase();
    if !name.starts_with("mcp__") {
        return name;
    }
    name.splitn(3, "__")
        .map(|part| {
            let mut clean = String::with_capacity(part.len());
            for c in part.chars() {
                let c = if c.is_ascii_alphanumeric() || c == '*' {
                    c
                } else {
                    '_'
                };
                if c != '_' || !clean.ends_with('_') {
                    clean.push(c);
                }
            }
            clean
        })
        .collect::<Vec<_>>()
        .join("__")
}

/// Whether `text` is `pattern`, where each `*` stands for any run of characters.
fn wildcard_matches(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(mut rest) = text.strip_prefix(parts.next().unwrap_or_default()) else {
        return false;
    };
    let Some(mut part) = parts.next() else {
        return rest.is_empty();
    };
    for next in parts {
        let Some(at) = rest.find(part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
        part = next;
    }
    rest.ends_with(part)
}

/// Whether a deny entry covers a built-in tool, or names MCP tools, which are only known once their
/// server runs.
fn deny_entry_names_a_tool(entry: &str) -> bool {
    static BUILTIN: LazyLock<Vec<String>> = LazyLock::new(builtin_tool_names);
    match_form(entry.trim()).starts_with("mcp__")
        || BUILTIN.iter().any(|tool| deny_entry_matches(entry, tool))
}

/// The host's own catalogue of built-in tools.
fn builtin_tool_names() -> Vec<String> {
    rightkit_agent_coding_tools::default_tool_render_classes()
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

fn skill_effects_summary(effects: &SkillEffects) -> Option<String> {
    let mut parts = Vec::new();
    if !effects.execution_mode.trim().is_empty() {
        parts.push(format!("executionMode={}", effects.execution_mode.trim()));
    }
    if !effects.allowed_tools.is_empty() {
        parts.push(format!("allowedTools={}", effects.allowed_tools.join(",")));
    }
    if !effects.disallowed_tools.is_empty() {
        parts.push(format!(
            "disallowedTools={}",
            effects.disallowed_tools.join(",")
        ));
    }
    if !effects.prompt.trim().is_empty() {
        parts.push(format!(
            "prompt={}",
            effects.prompt.trim().chars().take(240).collect::<String>()
        ));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn denied(entry: &str, tool: &str, arguments: &str) -> bool {
        refused(
            SkillEffects {
                disallowed_tools: vec![entry.into()],
                ..Default::default()
            },
            tool,
            arguments,
        )
    }

    fn allowed(entry: &str, tool: &str) -> bool {
        !refused(
            SkillEffects {
                allowed_tools: vec![entry.into()],
                ..Default::default()
            },
            tool,
            "{}",
        )
    }

    fn refused(effects: SkillEffects, tool: &str, arguments: &str) -> bool {
        let skill = TriggeredSkill {
            slug: "guard".into(),
            effects,
            ..Default::default()
        };
        let call = ToolCall {
            id: "c".into(),
            name: tool.into(),
            arguments_json: arguments.into(),
        };
        skill_effect_denial_for_matched_skills(&[skill], &call).is_some()
    }

    #[test]
    fn a_deny_entry_that_cannot_be_matched_exactly_still_denies() {
        for (entry, tool) in [
            ("Bash(rm *)", "shell"),
            ("Bash", "powershell"),
            ("bash", "shell"),
            ("shell(rm *)", "shell"),
            ("Write", "write_file"),
            ("Edit(src/**)", "apply_patch"),
            ("Write_File", "write_file"),
            ("mcp__git__*", "mcp__git__push"),
            ("mcp__git", "mcp__git__push"),
        ] {
            assert!(denied(entry, tool, "{}"), "{entry} {tool}");
        }
        assert!(denied(
            "mcp__git__push",
            "mcp_call",
            r#"{"name":"mcp__git__push"}"#
        ));
        for (entry, tool) in [
            ("Bash(rm *)", "read_file"),
            ("mcp__git", "mcp__github__push"),
            ("write", "read_file"),
        ] {
            assert!(!denied(entry, tool, "{}"), "{entry} {tool}");
        }
    }

    #[test]
    fn an_mcp_deny_entry_is_cleaned_like_the_tool_name() {
        let click = rightkit_mcp::sanitize_tool_name("chrome-devtools", "take.Screenshot");
        let create = rightkit_mcp::sanitize_tool_name("GitHub", "create-issue");
        for (entry, tool) in [
            ("mcp__chrome-devtools__*", &click),
            ("mcp__chrome-devtools", &click),
            ("mcp__chrome-devtools__take.Screenshot", &click),
            ("mcp__GitHub", &create),
            ("MCP__GitHub__Create-Issue", &create),
            ("mcp__*__*create*", &create),
            ("mcp__git*__create_issue", &create),
            ("*create*", &create),
            ("*chrome-devtools*", &click),
            (
                "mcp__mcp-proxy__github__create_issue",
                &rightkit_mcp::sanitize_tool_name("mcp-proxy", "github__create_issue"),
            ),
            (
                "mcp__mcp-proxy__github__*",
                &rightkit_mcp::sanitize_tool_name("mcp-proxy", "github__create_issue"),
            ),
        ] {
            assert!(denied(entry, tool, "{}"), "{entry} {tool}");
        }
        for (entry, tool) in [
            ("mcp__*__*delete*", &create),
            ("mcp__chrome", &click),
            ("mcp__*__create", &create),
        ] {
            assert!(!denied(entry, tool, "{}"), "{entry} {tool}");
        }
    }

    #[test]
    fn a_claude_name_denies_the_host_tools_of_its_kind() {
        for (entry, tool) in [
            ("AskUserQuestion", "ask_user"),
            ("Agent", "spawn_subagent"),
            ("Skill", "invoke_skill"),
            ("CronCreate", "schedule_cron"),
            ("CronDelete", "schedule_cron"),
            ("ListMcpResourcesTool", "list_mcp_resources"),
            ("Edit", "undo_edit"),
            ("Read", "view_image"),
            ("WebFetch", "recursive_fetch"),
            ("Bash*", "shell"),
            ("Bash*", "get_shell_output"),
            ("*Edit", "notebook"),
        ] {
            assert!(denied(entry, tool, "{}"), "{entry} {tool}");
        }
        assert!(!denied("Bash*", "read_file", "{}"));
    }

    #[test]
    fn denying_write_or_edit_denies_file_service_and_allowing_them_does_not_open_it() {
        for entry in ["Write", "Edit", "Edit(src/**)"] {
            assert!(denied(entry, "file_service", "{}"), "{entry}");
        }
        for entry in ["Write", "Edit"] {
            assert!(!allowed(entry, "file_service"), "{entry}");
        }
        assert!(allowed("file_service", "file_service"));
        assert!(!denied("Read", "file_service", "{}"));
    }

    #[test]
    fn a_bare_claude_name_allows_its_host_tools_and_no_other() {
        for (entry, tool) in [
            ("Read", "read_file"),
            ("Bash", "shell"),
            ("CronCreate", "schedule_cron"),
        ] {
            assert!(allowed(entry, tool), "{entry} {tool}");
        }
        for (entry, tool) in [
            ("Read", "write_file"),
            ("Bash(git *)", "shell"),
            ("Bash*", "shell"),
            ("CronList", "schedule_cron"),
            ("NotebookRead", "notebook"),
        ] {
            assert!(!allowed(entry, tool), "{entry} {tool}");
        }
    }

    #[test]
    fn every_claude_name_stands_for_tools_in_the_host_catalogue() {
        let builtin = builtin_tool_names();
        // `powershell` is registered only where PowerShell is installed, and `web_fetch` is a
        // name hosts know that no built-in tool carries.
        let elsewhere = ["powershell", "web_fetch"];
        for (claude, hosts) in CLAUDE_TOOLS {
            for host in hosts.iter().filter(|host| !elsewhere.contains(host)) {
                assert!(builtin.iter().any(|name| name == host), "{claude} {host}");
            }
            if *claude != "PowerShell" {
                assert!(
                    hosts.iter().any(|host| !elsewhere.contains(host)),
                    "{claude}"
                );
            }
        }
    }

    #[test]
    fn a_deny_entry_that_matches_no_tool_is_told_apart() {
        for entry in ["Bash(rm *)", "read_file", "mcp__anything", "Web*", "*"] {
            assert!(deny_entry_names_a_tool(entry), "{entry}");
        }
        for entry in ["EnterPlanMode", "mcp_git", "wrte_file", ""] {
            assert!(!deny_entry_names_a_tool(entry), "{entry}");
        }
    }
}
