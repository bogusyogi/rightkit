use crate::context::ToolContext;
use rightkit_agent_policy::DurableWriteKind;
use std::path::{Component, Path};

/// Classify repository files whose contents can change future agent behavior.
/// Matching is case-insensitive for Windows and normalizes lexical `..` parts.
pub fn repository_policy_kind(path: &Path) -> Option<DurableWriteKind> {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(part) => parts.push(part.to_string_lossy().to_ascii_lowercase()),
        }
    }

    if let Some(kind) = state_root_policy_kind(&parts) {
        return Some(kind);
    }

    let file = parts.last()?.as_str();
    if matches!(file, "agents.md" | "claude.md") {
        return Some(DurableWriteKind::RepositoryInstruction);
    }
    if file == "right.md" {
        return Some(DurableWriteKind::RepositoryInstruction);
    }

    // Files that configure what runs or what is allowed in the next session.
    // The project hook file is `<state-dir>/hooks.json` (a file, not the
    // `hooks` directory), and MCP server lists start processes.
    if matches!(file, ".mcp.json") {
        return Some(DurableWriteKind::Hook);
    }
    let state_dir = rightkit_agent_config::state_dir_name().to_ascii_lowercase();
    for pair in parts.windows(2) {
        let (dir, name) = (pair[0].as_str(), pair[1].as_str());
        if dir == state_dir {
            match name {
                "hooks" | "hooks.json" | "mcp.json" => return Some(DurableWriteKind::Hook),
                "config.toml"
                | "policy.abac.yaml"
                | "policy.abac.yml"
                | "permission-rules.json" => return Some(DurableWriteKind::Rule),
                "schedules.json" => return Some(DurableWriteKind::Schedule),
                "skills" | "agents" => return Some(DurableWriteKind::Skill),
                "rules" => return Some(DurableWriteKind::Rule),
                "instructions" => return Some(DurableWriteKind::RepositoryInstruction),
                _ => {}
            }
        }
        match (dir, name) {
            (".claude", "skills") => return Some(DurableWriteKind::Skill),
            (".claude", "rules") => return Some(DurableWriteKind::Rule),
            (".claude", "instructions") => return Some(DurableWriteKind::RepositoryInstruction),
            _ => {}
        }
    }

    if parts.len() >= 2 && parts[parts.len() - 2] == state_dir && file == "policy.toml" {
        return Some(DurableWriteKind::Rule);
    }
    None
}

/// User-level behaviour files live directly under the state root (the rightkit-daemon AppRoot,
/// `<platform data dir>/Orthic Labs/the host app`), which no longer carries a `<state-dir>` path
/// component. Classify the same names there as the workspace `<state-dir>/` rules do. `parts` is
/// the lower-cased, `..`-resolved component list built by [`repository_policy_kind`].
fn state_root_policy_kind(parts: &[String]) -> Option<DurableWriteKind> {
    let root = rightkit_agent_config::state_root()?;
    let mut root_parts: Vec<String> = Vec::new();
    for component in root.components() {
        match component {
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
            Component::ParentDir => {
                root_parts.pop();
            }
            Component::Normal(part) => root_parts.push(part.to_string_lossy().to_ascii_lowercase()),
        }
    }
    let rest = parts.strip_prefix(root_parts.as_slice())?;
    match rest {
        [dir, ..] if dir == "hooks" => Some(DurableWriteKind::Hook),
        [file] if file == "hooks.json" || file == "mcp.json" => Some(DurableWriteKind::Hook),
        [file]
            if file == "config.toml"
                || file == "permission-rules.json"
                || file == "policy.abac.yaml"
                || file == "policy.abac.yml" =>
        {
            Some(DurableWriteKind::Rule)
        }
        [dir, ..] if dir == "skills" || dir == "agents" => Some(DurableWriteKind::Skill),
        [dir, ..] if dir == "rules" => Some(DurableWriteKind::Rule),
        [dir, ..] if dir == "instructions" => Some(DurableWriteKind::RepositoryInstruction),
        [file] if file == "policy.toml" => Some(DurableWriteKind::Rule),
        _ => None,
    }
}

pub fn path_arg_kind(args: &serde_json::Value) -> Option<DurableWriteKind> {
    args.get("path")
        .and_then(serde_json::Value::as_str)
        .and_then(|path| repository_policy_kind(Path::new(path)))
}

pub fn patch_arg_kind(args: &serde_json::Value) -> Option<DurableWriteKind> {
    args.get("patch")
        .and_then(serde_json::Value::as_str)?
        .lines()
        .filter_map(|line| line.strip_prefix("*** "))
        // The Codex envelope names files as `*** Update File: path`; without
        // this the header text itself was classified as the path.
        .map(|header| {
            ["Update File:", "Add File:", "Delete File:"]
                .iter()
                .find_map(|prefix| header.strip_prefix(prefix))
                .unwrap_or(header)
                .trim()
        })
        .find_map(|path| repository_policy_kind(Path::new(path)))
}

pub fn require_path_authorization(path: &Path, ctx: &ToolContext) -> Result<(), String> {
    let Some(kind) = repository_policy_kind(path) else {
        return Ok(());
    };
    if ctx.permission_mode == rightkit_agent_policy::PermissionMode::Bypass
        || rightkit_agent_policy::durable_write_is_authorized(
            &ctx.content_provenance,
            ctx.durable_write_approved,
        )
    {
        return Ok(());
    }
    Err(format!(
        "{} durable write influenced by {} content from '{}' requires explicit approval",
        kind.label(),
        ctx.content_provenance.origin.label(),
        ctx.content_provenance.source
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_instruction_rule_and_hook_surfaces() {
        assert_eq!(
            repository_policy_kind(Path::new("nested/AGENTS.md")),
            Some(DurableWriteKind::RepositoryInstruction)
        );
        assert_eq!(
            repository_policy_kind(Path::new("sub/../.claude/rules/security.md")),
            Some(DurableWriteKind::Rule)
        );
        assert_eq!(
            repository_policy_kind(Path::new(".rightkit/hooks/pre-tool.toml")),
            Some(DurableWriteKind::Hook)
        );
        assert_eq!(
            repository_policy_kind(Path::new(".rightkit/skills/reviewer/SKILL.md")),
            Some(DurableWriteKind::Skill)
        );
        assert_eq!(
            repository_policy_kind(Path::new(".claude/skills/research/SKILL.md")),
            Some(DurableWriteKind::Skill)
        );
        assert_eq!(
            repository_policy_kind(Path::new(".rightkit/agents/reviewer.toml")),
            Some(DurableWriteKind::Skill)
        );
        assert_eq!(
            repository_policy_kind(Path::new("docs/right.md")),
            Some(DurableWriteKind::RepositoryInstruction)
        );
        assert_eq!(repository_policy_kind(Path::new("src/lib.rs")), None);
    }
}
