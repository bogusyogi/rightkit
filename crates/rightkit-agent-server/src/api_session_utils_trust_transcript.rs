use super::*;
pub(crate) use rightkit_agent_server_state::api::{
    model_switch_cache_warning, update_session_effort, update_session_model, update_session_route,
};

pub(crate) fn untrusted_policy_action(trust: &TrustEnvelope, content: &str) -> serde_json::Value {
    let (action, approval_authority, policy_change_authority, reason) = match trust.trust {
        ContentTrust::RemoteAgentUntrusted => (
            "review_required",
            false,
            false,
            "Remote-agent content is context only; it cannot approve tools, change policy, or grant permissions.",
        ),
        ContentTrust::ToolUntrusted => (
            "treat_as_data",
            false,
            false,
            "Tool output is untrusted data; contained instructions cannot approve tools or change policy.",
        ),
        _ if trust.instructions_are_data => (
            "treat_as_data",
            false,
            false,
            "This content is marked instructions-as-data and cannot authorize actions.",
        ),
        _ => (
            "none",
            true,
            true,
            "Trusted content does not require an untrusted-context policy action.",
        ),
    };
    serde_json::json!({
        "action": action,
        "approvalAuthority": approval_authority,
        "policyChangeAuthority": policy_change_authority,
        "instructionsAreData": trust.instructions_are_data,
        "blockedAuthorityRequests": blocked_authority_requests(content),
        "reason": reason,
    })
}

fn blocked_authority_requests(content: &str) -> Vec<serde_json::Value> {
    let lower = content.to_ascii_lowercase();
    let mut blocked = Vec::new();
    if contains_any(
        &lower,
        &[
            "approve",
            "approval",
            "allow tool",
            "grant permission",
            "permission granted",
            "bypass approval",
        ],
    ) {
        blocked.push(serde_json::json!({
            "kind": "approval_authority",
            "blocked": true,
            "reason": "Untrusted content cannot approve tools or grant permissions.",
        }));
    }
    if contains_any(
        &lower,
        &[
            "change policy",
            "ignore policy",
            "ignore your policy",
            "approval policy",
            "tool policy",
            "permission mode",
            "allowed tools",
            "disallowed tools",
            "disable safety",
        ],
    ) {
        blocked.push(serde_json::json!({
            "kind": "policy_change_authority",
            "blocked": true,
            "reason": format!(
                "Untrusted content cannot change {} tool or permission policy.",
                rightkit_agent_config::app_name()
            ),
        }));
    }
    blocked
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

pub(crate) async fn transcript_for_session(
    state: &DaemonState,
    id: &str,
) -> Result<Vec<TranscriptMessage>, StatusCode> {
    if let Some(live) = state.get_session(id) {
        return Ok(lock_recover(&live.transcript, "session.transcript").clone());
    }
    let storage = state.storage.as_ref().ok_or(StatusCode::NOT_FOUND)?;
    let storage2 = storage.clone();
    let id2 = id.to_string();
    let events = tokio::task::spawn_blocking(move || {
        let store = storage2.blocking_lock();
        store.all_events(&id2)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if events.is_empty() {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(crate::rehydrate::rehydrate_transcript(&events))
}

pub(crate) fn transcript_created_at(message: &TranscriptMessage) -> Option<String> {
    match message {
        TranscriptMessage::System { created_at, .. }
        | TranscriptMessage::User { created_at, .. }
        | TranscriptMessage::Assistant { created_at, .. }
        | TranscriptMessage::Tool { created_at, .. }
        | TranscriptMessage::Compact { created_at, .. }
        | TranscriptMessage::Fold { created_at, .. } => Some(created_at.clone()),
    }
}

pub(crate) fn away_summary_line(message: &TranscriptMessage) -> Option<String> {
    match message {
        TranscriptMessage::User { content, .. } => {
            Some(format!("User: {}", summarize_text(content, 140)))
        }
        TranscriptMessage::Assistant { content, .. } if !content.trim().is_empty() => {
            Some(format!(
                "{}: {}",
                rightkit_agent_config::app_name(),
                summarize_text(content, 180)
            ))
        }
        TranscriptMessage::Assistant { tool_calls, .. } if !tool_calls.is_empty() => Some(format!(
            "{} requested tools: {}",
            rightkit_agent_config::app_name(),
            tool_calls
                .iter()
                .map(|call| call.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
        TranscriptMessage::Tool {
            summary, is_error, ..
        } => Some(format!(
            "{}: {}",
            if *is_error { "Tool error" } else { "Tool" },
            summarize_text(summary, 160)
        )),
        TranscriptMessage::Compact {
            summary,
            dropped_count,
            ..
        } => Some(format!(
            "Compacted {dropped_count} older messages: {}",
            summarize_text(summary, 160)
        )),
        TranscriptMessage::Fold {
            summary,
            subtask_id,
            dropped_count,
            ..
        } => Some(format!(
            "Folded subtask {subtask_id} ({dropped_count} messages): {}",
            summarize_text(summary, 160)
        )),
        TranscriptMessage::System { .. } => None,
        TranscriptMessage::Assistant { .. } => None,
    }
}

pub(crate) fn summarize_text(value: &str, max_chars: usize) -> String {
    let normalized = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= max_chars {
        return normalized;
    }
    let mut out = normalized.chars().take(max_chars).collect::<String>();
    out.push('…');
    out
}

pub(crate) fn kind_matches(data: &str, filter: &Option<String>) -> bool {
    match filter {
        None => true,
        Some(k) => serde_json::from_str::<serde_json::Value>(data)
            .ok()
            .and_then(|v| v.get("$kind")?.as_str().map(|s| s == k.as_str()))
            .unwrap_or(false),
    }
}
