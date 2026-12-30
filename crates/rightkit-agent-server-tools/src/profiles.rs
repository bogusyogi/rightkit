//! Toolset definitions and role filters shared by CLI and live sessions.
use rightkit_agent_config::{HostConfig, ToolsetConfig};
use serde::Serialize;
use std::collections::BTreeMap;

pub const SCHEDULE_ADMIN_TOOLSET: &str = "schedule-admin";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolsetProfile {
    pub id: String,
    pub name: String,
    pub description: String,
    pub allowed_tools: Vec<String>,
    pub disallowed_tools: Vec<String>,
    pub read_only: bool,
    pub default_behavioral_skills: Vec<String>,
}

pub fn toolset_profiles_for_config(config: &HostConfig) -> Vec<ToolsetProfile> {
    let mut profiles = builtin_toolset_profiles();
    let configured = config.toolsets.iter().collect::<BTreeMap<_, _>>();
    for (id, config) in configured {
        let profile = toolset_profile_from_config(id, config);
        if let Some(existing) = profiles
            .iter_mut()
            .find(|candidate| candidate.id == profile.id)
        {
            *existing = profile;
        } else {
            profiles.push(profile);
        }
    }
    profiles
}

fn toolset_profile_from_config(id: &str, config: &ToolsetConfig) -> ToolsetProfile {
    let trimmed_id = id.trim();
    ToolsetProfile {
        id: trimmed_id.to_string(),
        name: if config.name.trim().is_empty() {
            trimmed_id.to_string()
        } else {
            config.name.trim().to_string()
        },
        description: config.description.trim().to_string(),
        allowed_tools: config.allowed_tools.clone(),
        disallowed_tools: config.disallowed_tools.clone(),
        read_only: config.read_only,
        default_behavioral_skills: config.default_behavioral_skills.clone(),
    }
}

pub fn apply_toolset_profile(
    profile: Option<&ToolsetProfile>,
    requested_allowed_tools: Vec<String>,
    requested_disallowed_tools: Vec<String>,
) -> (Vec<String>, Vec<String>) {
    let Some(profile) = profile else {
        return (requested_allowed_tools, requested_disallowed_tools);
    };

    let allowed = if profile.allowed_tools.is_empty() {
        requested_allowed_tools
    } else if requested_allowed_tools.is_empty() {
        profile.allowed_tools.clone()
    } else {
        requested_allowed_tools
            .into_iter()
            .filter(|tool| profile.allowed_tools.contains(tool))
            .collect()
    };

    let mut disallowed = profile.disallowed_tools.clone();
    for tool in requested_disallowed_tools {
        if !disallowed.contains(&tool) {
            disallowed.push(tool);
        }
    }
    let allowed = if disallowed.is_empty() {
        allowed
    } else {
        allowed
            .into_iter()
            .filter(|tool| !disallowed.contains(tool))
            .collect()
    };
    (allowed, disallowed)
}

pub fn builtin_toolset_profiles() -> Vec<ToolsetProfile> {
    vec![
        ToolsetProfile {
            id: "full".to_string(),
            name: "Full".to_string(),
            description: format!(
                "Default {} tool surface with normal permission policy enforcement.",
                rightkit_agent_config::app_name()
            ),
            allowed_tools: Vec::new(),
            disallowed_tools: Vec::new(),
            read_only: false,
            default_behavioral_skills: baseline_behavioral_skills(),
        },
        ToolsetProfile {
            id: "desktop-full".to_string(),
            name: "Desktop full".to_string(),
            description:
                "Full local desktop tool surface with normal permission policy enforcement."
                    .to_string(),
            allowed_tools: Vec::new(),
            disallowed_tools: Vec::new(),
            read_only: false,
            default_behavioral_skills: baseline_behavioral_skills(),
        },
        ToolsetProfile {
            id: "read-only".to_string(),
            name: "Read-only".to_string(),
            description:
                "Read/search/inspect only; no writes, shell execution, scheduling, or delegation."
                    .to_string(),
            allowed_tools: read_only_tool_names(),
            disallowed_tools: mutating_tool_names(),
            read_only: true,
            default_behavioral_skills: baseline_behavioral_skills(),
        },
        ToolsetProfile {
            id: "safe-research".to_string(),
            name: "Safe research".to_string(),
            description:
                "Read-only local and web research profile for inspecting context without mutation."
                    .to_string(),
            allowed_tools: names(&[
                "read_file",
                "search",
                "list_files",
                "git_read",
                "git_diff",
                "browser_fetch",
                "web_search",
                "recursive_fetch",
                "research_report",
                "tool_search",
                "context7",
                "get_time",
                "sequentialthinking",
                "ask_user",
            ]),
            disallowed_tools: mutating_tool_names(),
            read_only: true,
            default_behavioral_skills: baseline_behavioral_skills(),
        },
        ToolsetProfile {
            id: "review".to_string(),
            name: "Review".to_string(),
            description:
                "Code review profile for reading files, searching, inspecting git state, and checklists."
                    .to_string(),
            allowed_tools: names(&[
                "read_file",
                "search",
                "list_files",
                "git_read",
                "git_diff",
                "tool_search",
                "todo_write",
                "ask_user",
            ]),
            disallowed_tools: mutating_tool_names(),
            read_only: true,
            default_behavioral_skills: baseline_behavioral_skills(),
        },
        ToolsetProfile {
            id: "dev-safe".to_string(),
            name: "Dev safe".to_string(),
            description:
                "File-editing profile without shell, scheduling, browser control, messaging, or spawning."
                    .to_string(),
            allowed_tools: names(&[
                "read_file",
                "search",
                "list_files",
                "git_read",
                "git_diff",
                "write_file",
                "edit_file",
                "multi_edit",
                "apply_patch",
                "undo_edit",
                "tool_search",
                "todo_write",
                "ask_user",
                "finalize_artifact",
            ]),
            disallowed_tools: names(&[
                "shell",
                "powershell",
                "schedule_cron",
                "spawn_subagent",
                "task_create",
                "send_message",
                "browser",
            ]),
            read_only: false,
            default_behavioral_skills: baseline_behavioral_skills(),
        },
        ToolsetProfile {
            id: "coding-local".to_string(),
            name: "Coding local".to_string(),
            description:
                "Trusted local coding profile with file edits, git inspection, and local execution."
                    .to_string(),
            allowed_tools: names(&[
                "read_file",
                "search",
                "list_files",
                "lsp",
                "git_read",
                "git_diff",
                "write_file",
                "edit_file",
                "multi_edit",
                "apply_patch",
                "undo_edit",
                "shell",
                "powershell",
                "get_shell_output",
                "kill_shell",
                "repl",
                "task_create",
                "task_update",
                "task_get",
                "task_list",
                "task_output",
                "task_stop",
                "tool_search",
                "todo_write",
                "ask_user",
                "finalize_artifact",
            ]),
            disallowed_tools: names(&["schedule_cron", "spawn_subagent", "send_message", "browser"]),
            read_only: false,
            default_behavioral_skills: baseline_behavioral_skills(),
        },
        ToolsetProfile {
            id: "cron-safe".to_string(),
            name: "Cron safe".to_string(),
            description:
                "Scheduled-agent profile for deterministic review/research jobs without schedule administration."
                    .to_string(),
            allowed_tools: names(&[
                "read_file",
                "search",
                "list_files",
                "git_read",
                "git_diff",
                "browser_fetch",
                "web_search",
                "tool_search",
                "todo_write",
                "ask_user",
                "finalize_artifact",
            ]),
            disallowed_tools: names(&[
                "shell",
                "powershell",
                "schedule_cron",
                "spawn_subagent",
                "task_create",
                "send_message",
                "browser",
            ]),
            read_only: false,
            default_behavioral_skills: baseline_behavioral_skills(),
        },
        ToolsetProfile {
            id: "telegram-remote".to_string(),
            name: "Telegram remote".to_string(),
            description:
                "Remote-control profile for Telegram sessions: inspect, summarize, and ask back only."
                    .to_string(),
            allowed_tools: names(&[
                "read_file",
                "search",
                "list_files",
                "git_diff",
                "browser_fetch",
                "web_search",
                "tool_search",
                "ask_user",
            ]),
            disallowed_tools: mutating_tool_names(),
            read_only: true,
            default_behavioral_skills: baseline_behavioral_skills(),
        },
        ToolsetProfile {
            id: "research-gateway".to_string(),
            name: "Research gateway".to_string(),
            description:
                "Higher-level research gateway profile with read-only local, web, and MCP discovery."
                    .to_string(),
            allowed_tools: names(&[
                "read_file",
                "search",
                "list_files",
                "git_read",
                "git_diff",
                "browser_fetch",
                "web_search",
                "recursive_fetch",
                "research_report",
                "list_mcp_tools",
                "list_mcp_sources",
                "list_mcp_resources",
                "read_mcp_resource",
                "tool_search",
                "context7",
                "get_time",
                "sequentialthinking",
                "ask_user",
            ]),
            disallowed_tools: mutating_tool_names(),
            read_only: true,
            default_behavioral_skills: baseline_behavioral_skills(),
        },
        ToolsetProfile {
            id: SCHEDULE_ADMIN_TOOLSET.to_string(),
            name: "Schedule admin".to_string(),
            description:
                "Explicit scheduled-job profile allowed to create, list, and cancel schedules."
                    .to_string(),
            allowed_tools: names(&[
                "read_file",
                "search",
                "list_files",
                "git_read",
                "git_diff",
                "schedule_cron",
                "tool_search",
                "todo_write",
                "ask_user",
                "finalize_artifact",
            ]),
            disallowed_tools: mutating_tool_names()
                .into_iter()
                .filter(|tool| tool != "schedule_cron")
                .collect(),
            read_only: false,
            default_behavioral_skills: baseline_behavioral_skills(),
        },
        ToolsetProfile {
            id: "orchestrator".to_string(),
            name: "Orchestrator".to_string(),
            description: "Role matrix 2026-11-07: plans and delegates; sees code only through git and its workers' reports, never reads, edits or runs anything itself.".to_string(),
            allowed_tools: names(&[
                "git_read",
                "git_diff",
                "spawn_subagent",
                "wait_for_subagents",
                "send_message",
                "todo_write",
                "tool_search",
                "ask_user",
                "finalize_artifact",
            ]),
            disallowed_tools: names(&[
                "read_file",
                "search",
                "list_files",
                "lsp",
                "write_file",
                "edit_file",
                "multi_edit",
                "apply_patch",
                "undo_edit",
                "notebook",
                "file_service",
                "git_write",
                "shell",
                "powershell",
                "get_shell_output",
                "kill_shell",
                "repl",
                "exec",
                "web_search",
                "browser_fetch",
                "recursive_fetch",
                "research_report",
                "browser",
                "schedule_cron",
            ]),
            read_only: true,
            default_behavioral_skills: baseline_behavioral_skills(),
        },
        ToolsetProfile {
            id: "auditor".to_string(),
            name: "Auditor".to_string(),
            description: "Role matrix 2026-11-07: judges evidence a reader gathered; may spawn readers (limit with spawnable-roles), never reads, edits or runs anything itself.".to_string(),
            allowed_tools: names(&[
                "spawn_subagent",
                "wait_for_subagents",
                "send_message",
                "todo_write",
                "tool_search",
                "ask_user",
                "finalize_artifact",
            ]),
            disallowed_tools: names(&[
                "read_file",
                "search",
                "list_files",
                "lsp",
                "git_read",
                "git_diff",
                "write_file",
                "edit_file",
                "multi_edit",
                "apply_patch",
                "undo_edit",
                "notebook",
                "file_service",
                "git_write",
                "shell",
                "powershell",
                "get_shell_output",
                "kill_shell",
                "repl",
                "exec",
                "web_search",
                "browser_fetch",
                "recursive_fetch",
                "research_report",
                "browser",
                "schedule_cron",
            ]),
            read_only: true,
            default_behavioral_skills: baseline_behavioral_skills(),
        },
        ToolsetProfile {
            id: "coder".to_string(),
            name: "Coder".to_string(),
            description: "Role matrix 2026-11-07: reads, edits, builds and tests in the workspace; does not delegate or browse.".to_string(),
            allowed_tools: names(&[
                "read_file",
                "search",
                "list_files",
                "lsp",
                "git_read",
                "git_diff",
                "write_file",
                "edit_file",
                "multi_edit",
                "apply_patch",
                "undo_edit",
                "notebook",
                "file_service",
                "git_write",
                "shell",
                "powershell",
                "get_shell_output",
                "kill_shell",
                "repl",
                "exec",
                "todo_write",
                "tool_search",
                "ask_user",
                "finalize_artifact",
            ]),
            disallowed_tools: names(&[
                "web_search",
                "browser_fetch",
                "recursive_fetch",
                "research_report",
                "browser",
                "spawn_subagent",
                "wait_for_subagents",
                "send_message",
                "schedule_cron",
            ]),
            read_only: false,
            default_behavioral_skills: baseline_behavioral_skills(),
        },
        ToolsetProfile {
            id: "verifier".to_string(),
            name: "Verifier".to_string(),
            description: "Issue 489 (Adrian, 2026-11-09): inspects and runs checks; its shell runs read-only on the workspace (sandbox write access is withheld); no edits, web or delegation.".to_string(),
            allowed_tools: names(&[
                "read_file",
                "search",
                "list_files",
                "lsp",
                "git_read",
                "git_diff",
                "shell",
                "get_shell_output",
                "kill_shell",
                "todo_write",
                "tool_search",
                "ask_user",
                "finalize_artifact",
            ]),
            disallowed_tools: names(&[
                "write_file",
                "edit_file",
                "multi_edit",
                "apply_patch",
                "undo_edit",
                "notebook",
                "file_service",
                "git_write",
                "powershell",
                "repl",
                "exec",
                "web_search",
                "browser_fetch",
                "recursive_fetch",
                "research_report",
                "browser",
                "spawn_subagent",
                "wait_for_subagents",
                "send_message",
                "schedule_cron",
            ]),
            read_only: true,
            default_behavioral_skills: baseline_behavioral_skills(),
        },
        ToolsetProfile {
            id: "reader".to_string(),
            name: "Reader".to_string(),
            description: "Role matrix 2026-11-07: reads, searches and inspects git for another role; no edits, shell, web or delegation.".to_string(),
            allowed_tools: names(&[
                "read_file",
                "search",
                "list_files",
                "lsp",
                "git_read",
                "git_diff",
                "todo_write",
                "tool_search",
                "ask_user",
                "finalize_artifact",
            ]),
            disallowed_tools: names(&[
                "write_file",
                "edit_file",
                "multi_edit",
                "apply_patch",
                "undo_edit",
                "notebook",
                "file_service",
                "git_write",
                "shell",
                "powershell",
                "get_shell_output",
                "kill_shell",
                "repl",
                "exec",
                "web_search",
                "browser_fetch",
                "recursive_fetch",
                "research_report",
                "browser",
                "spawn_subagent",
                "wait_for_subagents",
                "send_message",
                "schedule_cron",
            ]),
            read_only: true,
            default_behavioral_skills: baseline_behavioral_skills(),
        },
        ToolsetProfile {
            id: "researcher".to_string(),
            name: "Researcher".to_string(),
            description: "Role matrix 2026-11-07: local reading plus web research; no edits, shell or delegation.".to_string(),
            allowed_tools: names(&[
                "read_file",
                "search",
                "list_files",
                "lsp",
                "git_read",
                "git_diff",
                "web_search",
                "browser_fetch",
                "recursive_fetch",
                "research_report",
                "todo_write",
                "tool_search",
                "ask_user",
                "finalize_artifact",
            ]),
            disallowed_tools: names(&[
                "write_file",
                "edit_file",
                "multi_edit",
                "apply_patch",
                "undo_edit",
                "notebook",
                "file_service",
                "git_write",
                "shell",
                "powershell",
                "get_shell_output",
                "kill_shell",
                "repl",
                "exec",
                "spawn_subagent",
                "wait_for_subagents",
                "send_message",
                "browser",
                "schedule_cron",
            ]),
            read_only: true,
            default_behavioral_skills: baseline_behavioral_skills(),
        },
    ]
}

fn baseline_behavioral_skills() -> Vec<String> {
    vec!["cr-baseline-behavior".to_string()]
}

fn read_only_tool_names() -> Vec<String> {
    let mut names = crate::session_tool_catalog::default_tool_capabilities()
        .into_iter()
        .filter(|tool| tool.read_only)
        .map(|tool| tool.name)
        .collect::<Vec<_>>();
    names.sort();
    names
}

fn mutating_tool_names() -> Vec<String> {
    let mut names = crate::session_tool_catalog::default_tool_capabilities()
        .into_iter()
        .filter(|tool| !tool.read_only)
        .map(|tool| tool.name)
        .collect::<Vec<_>>();
    names.sort();
    names
}

fn names(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_string()).collect()
}

/// Issue 489: the built-in role packs name these toolsets; each maps to a real profile.
/// `None` for a name no pack uses (resolved as a profile id as-is).
pub fn role_pack_toolset_profile(pack_toolset: &str) -> Option<&'static str> {
    match pack_toolset.trim() {
        "coding" => Some("coder"),
        "orchestration-readonly" => Some("orchestrator"),
        "verification-readonly" => Some("verifier"),
        _ => None,
    }
}

/// Look up the built-in profile before applying host configuration.
pub fn builtin_toolset_profile(id: &str) -> Option<ToolsetProfile> {
    builtin_toolset_profiles()
        .into_iter()
        .find(|profile| profile.id == id)
}
