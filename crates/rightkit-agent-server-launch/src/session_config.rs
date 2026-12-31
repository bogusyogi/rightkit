//! Session options, routing defaults and automatic titles.
use axum::http::StatusCode;
use rightkit_agent_daemon::EngineConfig;
use rightkit_agent_engine_core::Conduit;
use rightkit_agent_engine_protocol::{now_iso, ProtocolEvent, TranscriptMessage};
use rightkit_agent_server_live::budget::SessionRuntimeOptions;
use rightkit_agent_server_log::{lock_recover, SharedStorage};
use std::sync::{Arc, Mutex};

pub fn normalize_mcp_channel(channel: Option<String>) -> String {
    let normalized = channel
        .as_deref()
        .unwrap_or("desktop")
        .trim()
        .to_ascii_lowercase();
    if normalized.is_empty() {
        "desktop".to_string()
    } else {
        normalized
    }
}

pub fn normalize_driver_kind(kind: Option<String>) -> Result<String, String> {
    let normalized = kind
        .as_deref()
        .unwrap_or("native")
        .trim()
        .to_ascii_lowercase();
    match normalized.as_str() {
        "native" | "codex" | "claude" | "grok" | "cursor" | "cline" | "commandcode" => {
            Ok(normalized)
        }
        _ => Err("driverKind must name native or a registered CLI provider".to_string()),
    }
}

pub fn normalize_effort(effort: Option<String>) -> Result<Option<String>, String> {
    let Some(raw) = effort else {
        return Ok(None);
    };
    let normalized = raw.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return Ok(None);
    }
    match normalized.as_str() {
        "low" | "medium" | "high" | "xhigh" | "max" => Ok(Some(normalized)),
        _ => Err(format!(
            "Invalid effort '{raw}'. Expected one of: low, medium, high, xhigh, max."
        )),
    }
}

pub fn normalize_thinking_budget(tokens: Option<u32>) -> Result<Option<u32>, String> {
    match tokens {
        Some(0) => Err("thinkingBudgetTokens must be greater than zero".to_string()),
        Some(tokens) => Ok(Some(tokens)),
        None => Ok(None),
    }
}

/// Canonical separator form for paths crossing the JSON/API boundary.
/// Filesystem operations keep the host-native path; public payloads do not.
pub fn api_workspace_root(workspace_root: &str) -> String {
    workspace_root.trim().replace('\\', "/")
}

/// One key function for every trust reader and writer (rules 11, 60).
pub fn workspace_trust_key(workspace_root: &str) -> String {
    rightkit_agent_config::workspace_trust_key(workspace_root)
}

pub fn workspace_trust_label(trust: rightkit_agent_policy::WorkspaceTrust) -> &'static str {
    match trust {
        rightkit_agent_policy::WorkspaceTrust::Untrusted => "untrusted",
        rightkit_agent_policy::WorkspaceTrust::Trusted => "trusted",
        rightkit_agent_policy::WorkspaceTrust::Sandboxed => "sandboxed",
        rightkit_agent_policy::WorkspaceTrust::Locked => "locked",
    }
}

pub fn parse_workspace_trust_label(raw: &str) -> Option<rightkit_agent_policy::WorkspaceTrust> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "untrusted" => Some(rightkit_agent_policy::WorkspaceTrust::Untrusted),
        "trusted" => Some(rightkit_agent_policy::WorkspaceTrust::Trusted),
        "sandboxed" => Some(rightkit_agent_policy::WorkspaceTrust::Sandboxed),
        "locked" => Some(rightkit_agent_policy::WorkspaceTrust::Locked),
        _ => None,
    }
}

pub fn merge_active_skill_ids(defaults: Option<&[String]>, explicit: &[String]) -> Vec<String> {
    let mut merged = Vec::new();
    for skill in defaults.unwrap_or(&[]).iter().chain(explicit.iter()) {
        let skill = skill.trim();
        if !skill.is_empty() && !merged.iter().any(|existing| existing == skill) {
            merged.push(skill.to_string());
        }
    }
    merged
}

pub fn validate_execution_backend(
    registry: &rightkit_sandbox::execution::ExecutionBackendRegistry,
    requested: Option<&str>,
) -> Result<Option<String>, StatusCode> {
    let Some(backend) = requested.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if registry.get(backend).is_none() {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(Some(backend.to_string()))
}

pub fn build_session_tool_registry_for_plugins(
    request: crate::session_tool_catalog::SessionToolRegistryRequest<'_>,
) -> rightkit_agent_coding_tools::ToolRegistry {
    crate::session_tool_catalog::build_session_tool_registry_for_plugins(request)
}

pub fn web_search_config_from_config(
    config: &rightkit_agent_config::HostConfig,
) -> Option<rightkit_agent_coding_tools::WebSearchConfig> {
    let provider = config
        .tools
        .web_search_provider
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            rightkit_llm::agent_providers::load_api_key("tinyfish")
                .is_some()
                .then(|| "tinyfish".to_string())
        })?;
    let api_key = config
        .tools
        .web_search_api_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_default();
    if provider != "tinyfish" && api_key.is_empty() {
        return None;
    }
    Some(rightkit_agent_coding_tools::WebSearchConfig {
        provider,
        api_key: api_key.to_string(),
    })
}

/// Compose an agent's runtime system prompt: its authored charter plus a
/// generated scaffold naming its role, tier, tool ceiling, and boundaries, and
/// requiring a concise handoff at the end so the Conductor and downstream
/// agents get a usable result.
pub fn compose_agent_persona(
    d: &rightkit_agent_orchestration::coding::registry::AgentDescriptor,
) -> String {
    let tools = if d.allowed_tools.is_empty() {
        "none — read-only reasoning".to_string()
    } else {
        d.allowed_tools.join(", ")
    };
    // Safety-pack gates for agents that can change files: reproduce before
    // fixing, verify the change actually works, keep docs in sync, and never
    // edit tests just to make them pass.
    let can_write = d
        .allowed_tools
        .iter()
        .any(|t| t == "write_file" || t == "apply_patch");
    let safety_pack = if can_write {
        "\n\nEngineering gates you MUST follow:\n\
         - Repro-before-fix: for a bug, first reproduce it (a failing check) before changing code.\n\
         - Verify-live: after your change, actually run the relevant build/tests and confirm they pass.\n\
         - Docs-sync: if behavior changes, update the affected docs/comments in the same pass.\n\
         - Never weaken or rewrite tests just to make them pass; fix the code, not the test."
    } else {
        ""
    };
    format!(
        "{charter}\n\n---\n\nYou are the '{role}' agent (tier {tier}). Tools available to you: \
         {tools}. {boundary} Stay strictly within your role: if the task needs capabilities you \
         do not have, say so and stop rather than overstepping. End your work with a short \
         handoff — what you did, what you produced, and anything the next agent or the Conductor \
         must know.{safety_pack}",
        charter = d.system_prompt,
        role = d.role,
        tier = d.escalation_tier,
        tools = tools,
        boundary = d.tool_description,
    )
}

pub fn stored_session_permission_mode(config_json: &str) -> &'static str {
    resumed_permission_mode(config_json).0.wire_name()
}

/// The permission mode a resumed session starts in (sessions rule 35). A
/// stored Ask or Plan is restored. Bypass, and every mode more permissive than
/// Ask, is never restored: the session resumes in Ask. The second value is the
/// stored mode when it was lowered, so the caller can show a notice. A session
/// with no stored mode (a child included) resumes in Ask.
pub fn resumed_permission_mode(
    config_json: &str,
) -> (
    rightkit_agent_policy::PermissionMode,
    Option<rightkit_agent_policy::PermissionMode>,
) {
    use rightkit_agent_policy::PermissionMode;
    let stored = serde_json::from_str::<serde_json::Value>(config_json)
        .ok()
        .and_then(|cfg| {
            cfg.get("permissionMode")
                .and_then(|value| value.as_str())
                .and_then(rightkit_agent_policy::parse_permission_mode_strict)
        });
    match stored {
        Some(mode @ (PermissionMode::Ask | PermissionMode::Plan)) => (mode, None),
        Some(other) => (PermissionMode::Ask, Some(other)),
        None => (PermissionMode::Ask, None),
    }
}

pub fn session_runtime_options_from_config(config_json: &str) -> SessionRuntimeOptions {
    let cfg: serde_json::Value =
        serde_json::from_str(config_json).unwrap_or(serde_json::Value::Null);
    let string_field = |key: &str| {
        cfg.get(key)
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    let string_list = |key: &str| {
        cfg.get(key)
            .and_then(|value| value.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str())
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    SessionRuntimeOptions {
        model: string_field("model"),
        provider_id: string_field("providerId"),
        inference_selection: cfg
            .get("inferenceSelection")
            .cloned()
            .and_then(|value| serde_json::from_value(value).ok()),
        inference_fingerprint: string_field("inferenceFingerprint"),
        allowed_tools: string_list("allowedTools"),
        disallowed_tools: string_list("disallowedTools"),
        toolset: string_field("toolset"),
        own_toolset: string_field("ownToolset"),
        active_skills: string_list("activeSkills"),
        execution_backend: string_field("executionBackend"),
        execution_workspace_id: string_field("executionWorkspaceId"),
        execution_network_profile: string_field("executionNetworkProfile"),
        driver_kind: string_field("driverKind")
            .and_then(|value| normalize_driver_kind(Some(value)).ok())
            .unwrap_or_else(|| "native".to_string()),
        mcp_channel: string_field("mcpChannel").unwrap_or_else(|| "desktop".to_string()),
        spec_id: string_field("specId"),
        effort: string_field("effort"),
        thinking_budget_tokens: cfg
            .get("thinkingBudgetTokens")
            .and_then(|value| value.as_u64())
            .and_then(|value| u32::try_from(value).ok()),
        disable_thinking: cfg
            .get("disableThinking")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
        safe_mode: cfg
            .get("safeMode")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
        forked_from_session_id: string_field("forkedFromSessionId"),
        budget_ceiling_usd: cfg
            .get("budgetCeilingUsd")
            .and_then(|value| value.as_f64())
            .filter(|value| value.is_finite() && *value > 0.0),
        // Prompt-shaping flags are persisted so a resumed session rebuilds the
        // byte-identical system prompt (stable provider cache prefix).
        brief_default: cfg
            .get("briefDefault")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
        fable_mode: cfg
            .get("fableMode")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
        // The run's prompt overlays (`--system-prompt`, `--append-system-prompt`
        // with the unattended note, `--bare`, `--add-dir`) are stored with the
        // session so a resumed run rebuilds the same system prompt.
        system_prompt: cfg
            .get("systemPrompt")
            .and_then(|value| value.as_str())
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        append_system_prompt: cfg
            .get("appendSystemPrompt")
            .and_then(|value| value.as_str())
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        output_schema: cfg
            .get("outputSchema")
            .filter(|value| value.is_object())
            .cloned(),
        bare: cfg
            .get("bare")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
        add_dir: string_list("addDir"),
        ..SessionRuntimeOptions::default()
    }
}

/// Whether `title` is a placeholder the daemon replaces with a generated title: empty, or one of
/// the names clients give a session before it has one (`run` and `exec` create theirs as
/// "CLI session"; the terminal's picker and the web client treat the same three as unnamed).
pub fn should_auto_title(title: &str) -> bool {
    let trimmed = title.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("new session")
        || trimmed.eq_ignore_ascii_case("default session")
        || trimmed.eq_ignore_ascii_case("cli session")
}

pub fn should_auto_title_for_workspace(title: &str, workspace_root: &str) -> bool {
    if should_auto_title(title) {
        return true;
    }
    let workspace_name = workspace_root
        .trim()
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim();
    !workspace_name.is_empty() && title.trim().eq_ignore_ascii_case(workspace_name)
}

/// The session an automatic title is generated for: its id and workspace, and the shared
/// title and update-time cells the generated title is written into.
pub struct AutoTitleSession {
    pub session_id: String,
    pub title: Arc<Mutex<String>>,
    pub updated_at: Arc<Mutex<String>>,
    pub workspace_root: String,
}

pub fn spawn_auto_title_task(
    session: AutoTitleSession,
    conduit: Arc<Conduit>,
    storage: Option<SharedStorage>,
    engine_cfg: EngineConfig,
    transcript: Vec<TranscriptMessage>,
) {
    let AutoTitleSession {
        session_id,
        title,
        updated_at,
        workspace_root,
    } = session;
    tokio::spawn(async move {
        if !should_auto_title_for_workspace(&lock_recover(&title, "session.title"), &workspace_root)
        {
            return;
        }
        let Some(generated) = generate_session_title(engine_cfg, &transcript).await else {
            return;
        };
        if !should_auto_title_for_workspace(&lock_recover(&title, "session.title"), &workspace_root)
        {
            return;
        }

        let now = now_iso();
        let final_title = if let Some(store) = storage {
            let id = session_id.clone();
            let base = generated.clone();
            let updated = now.clone();
            let session_id_for_log = session_id.clone();
            let result = tokio::task::spawn_blocking(move || {
                let s = store.blocking_lock();
                let taken: std::collections::HashSet<String> = s
                    .list_sessions()
                    .map(|rows| {
                        rows.into_iter()
                            .filter(|row| row.id != id)
                            .map(|row| row.title.trim().to_lowercase())
                            .collect()
                    })
                    .unwrap_or_default();
                let unique = uniquify_title(&base, &taken);
                s.rename_session(&id, &unique, &updated).map(|()| unique)
            })
            .await;
            match result {
                Ok(Ok(unique)) => unique,
                Ok(Err(err)) => {
                    tracing::warn!(session_id = %session_id_for_log, error = %err, "auto-title persist failed");
                    generated
                }
                Err(err) => {
                    tracing::warn!(session_id = %session_id_for_log, error = %err, "auto-title task join failed");
                    generated
                }
            }
        } else {
            generated
        };
        *lock_recover(&title, "session.title") = final_title.clone();
        *lock_recover(&updated_at, "session.updated_at") = now.clone();
        let seq = conduit.next_seq();
        conduit.publish(ProtocolEvent::SessionTitleUpdated {
            session_id,
            seq,
            created_at: now,
            title: final_title,
        });
    });
}

/// Make a generated session title unique against the other sessions' titles
/// (case-insensitive). Collisions get a ` · N` ordinal; after nine takes the
/// ordinal keeps climbing until a free name is found, so the loop always
/// terminates with a distinct title.
pub fn uniquify_title(base: &str, taken_lowercase: &std::collections::HashSet<String>) -> String {
    let trimmed = base.trim();
    if !taken_lowercase.contains(&trimmed.to_lowercase()) {
        return trimmed.to_string();
    }
    let mut n = 2usize;
    loop {
        let candidate = format!("{trimmed} · {n}");
        if !taken_lowercase.contains(&candidate.to_lowercase()) {
            return candidate;
        }
        n += 1;
    }
}

async fn generate_session_title(
    engine_cfg: EngineConfig,
    transcript: &[TranscriptMessage],
) -> Option<String> {
    let prompt = session_title_prompt(transcript)?;
    let messages = vec![
        serde_json::json!({
            "role": "system",
            "content": "Create a short title for this coding session. Return only the title, no quotes, no punctuation at the end, 3 to 8 words."
        }),
        serde_json::json!({
            "role": "user",
            "content": prompt,
        }),
    ];
    let turn = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        crate::provider_client::complete_projection(&engine_cfg, messages),
    )
    .await
    .ok()?
    .ok()?;
    sanitize_generated_session_title(&turn.text)
}

pub fn session_title_prompt(transcript: &[TranscriptMessage]) -> Option<String> {
    let first_user = transcript.iter().find_map(|message| match message {
        TranscriptMessage::User { content, .. } => Some(scrub_system_reminders(content)),
        _ => None,
    })?;
    let first_assistant = transcript.iter().find_map(|message| match message {
        TranscriptMessage::Assistant { content, .. } if !content.trim().is_empty() => {
            Some(content.trim().to_string())
        }
        _ => None,
    })?;

    Some(format!(
        "User request:\n{}\n\nAssistant response:\n{}",
        first_user.trim().chars().take(1200).collect::<String>(),
        first_assistant
            .trim()
            .chars()
            .take(1200)
            .collect::<String>()
    ))
}

pub fn sanitize_generated_session_title(raw: &str) -> Option<String> {
    let first_line = raw.lines().find(|line| !line.trim().is_empty())?.trim();
    let unquoted = first_line
        .trim_matches(['"', '\'', '`', '*', '#', '.', ':', '-'])
        .trim();
    let without_prefix = unquoted
        .strip_prefix("Title:")
        .or_else(|| unquoted.strip_prefix("title:"))
        .unwrap_or(unquoted)
        .trim();
    let cleaned = without_prefix
        .trim_matches(['"', '\'', '`', '*', '#', '.', ':', '-'])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let cleaned = cleaned
        .chars()
        .filter(|ch| !ch.is_control())
        .take(80)
        .collect::<String>()
        .trim()
        .to_string();

    if should_auto_title(&cleaned) || cleaned.len() < 3 {
        None
    } else {
        Some(cleaned)
    }
}

fn scrub_system_reminders(content: &str) -> String {
    let mut remaining = content;
    let mut out = String::new();
    loop {
        let Some(start) = remaining.find("<system-reminder>") else {
            out.push_str(remaining);
            break;
        };
        out.push_str(&remaining[..start]);
        let after_start = &remaining[start + "<system-reminder>".len()..];
        let Some(end) = after_start.find("</system-reminder>") else {
            break;
        };
        remaining = &after_start[end + "</system-reminder>".len()..];
    }
    out
}

#[cfg(test)]
mod placeholder_title_tests {
    use super::{should_auto_title, should_auto_title_for_workspace};

    #[test]
    fn a_cli_session_is_titled_like_any_unnamed_session() {
        for placeholder in [
            "",
            "  ",
            "New session",
            "default session",
            "CLI session",
            "cli Session",
        ] {
            assert!(should_auto_title(placeholder), "{placeholder:?}");
        }
        assert!(should_auto_title_for_workspace("CLI session", "/work/app"));
        assert!(should_auto_title_for_workspace("app", "/work/app/"));
        for named in ["Fix the parser", "CLI sessions", "my CLI session notes"] {
            assert!(!should_auto_title(named), "{named:?}");
            assert!(
                !should_auto_title_for_workspace(named, "/work/app"),
                "{named:?}"
            );
        }
    }
}
