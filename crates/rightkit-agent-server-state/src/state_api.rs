//! Concrete session state and operations required by both HTTP and local execution.

use crate::api_stores::{
    append_message_history_row, append_permission_denial_row, default_instincts_store_path,
    default_message_store_path, default_permission_denial_store_path,
    default_permission_rule_store_path, default_team_store_path,
    default_workspace_trust_store_path, load_message_history_store, load_permission_denial_store,
    load_permission_rule_store, load_team_store, load_workspace_trust_store, MessageHistoryRow,
    PermissionDenialRow, PersistentPermissionRuleStore, WorkspaceTrustStore,
};
use axum::http::StatusCode;
use rightkit_agent_engine_api_integrations::plugin_manifest::{
    default_plugin_dir, default_plugin_marketplace_path,
};
use rightkit_agent_engine_core::{agents::website_designer_system_prompt, Conduit};
use rightkit_agent_engine_protocol::{ContentTrust, ProtocolEvent, TranscriptMessage};
use rightkit_agent_engine_runtime_middleware::{MiddlewarePhase, RuntimeSpan};
use rightkit_agent_orchestration::coding::{
    registry::AgentRegistry, ClassifierComplexity, ClassifierOutcome, DispatchClassifier,
};
use rightkit_agent_recipes::RecipeStore;
use rightkit_agent_server_launch::{
    defaults::*,
    execution::{
        resolve_execution_backend_network_profile, resolve_execution_backend_resource_limits,
    },
    skills::{default_skills_dirs, skill_runtime_context_with_behavioral},
};
pub use rightkit_agent_server_launch::{prompt::*, session_config::*};
pub use rightkit_agent_server_live::events::*;
pub use rightkit_agent_server_live::live_session::{
    session_state_note, session_state_text, touch_session,
};
pub use rightkit_agent_server_log::{append_event_via_storage_authority, now_millis};
pub use rightkit_agent_server_session::reminders::*;
use rightkit_agent_server_tools::profiles::apply_toolset_profile;
use std::{
    collections::{HashMap, HashSet},
    path::{Path as FsPath, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

#[path = "api_state.rs"]
pub mod api_state;
pub use api_state::*;

pub use rightkit_agent_daemon::enforce_trusted_source_authority;

pub fn require_license_feature(state: &DaemonState, feature: &str) -> Result<(), StatusCode> {
    if state.has_license_feature(feature) {
        Ok(())
    } else {
        Err(StatusCode::PAYMENT_REQUIRED)
    }
}

/// Read workspace trust from the canonical persisted trust store. The CLI and
/// TUI share the same JSON store used by the workspace-trust API.
pub fn workspace_trust_for(workspace_root: &str) -> rightkit_agent_policy::WorkspaceTrust {
    use rightkit_agent_policy::WorkspaceTrust;

    // Rule 60: the nearest recorded ancestor decides.
    let path = crate::api_stores::default_workspace_trust_store_path();
    let store = crate::api_stores::load_workspace_trust_store(&path);
    rightkit_agent_config::nearest_trust_record(workspace_root, |key| store.projects.get(key))
        .and_then(|record| crate::api::parse_workspace_trust_label(&record.trust))
        .unwrap_or(WorkspaceTrust::Untrusted)
}

pub fn read_mcp_config_file(
    path: &FsPath,
) -> Result<rightkit_mcp::agent_mcp::McpConfigFile, String> {
    if !path.exists() {
        return Ok(rightkit_mcp::agent_mcp::McpConfigFile::default());
    }
    let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    serde_json::from_str::<rightkit_mcp::agent_mcp::McpConfigFile>(&raw).map_err(|e| e.to_string())
}

pub fn load_workspace_config_with_env(workspace: &FsPath) -> rightkit_agent_config::HostConfig {
    // One loader for both paths (issue 445 review): the granted path differs only in the
    // grant bit, so the two cannot drift.
    crate::daemon_state::load_workspace_config_granted(workspace, false)
}

/// The fixed Pro feature set a daemon starts with. It is consulted only when licence enforcement
/// is on (`DaemonState::license_enforced`, off today: B15, nothing is enforced); the set equals the
/// names the licence server issues for the app's Pro product (licensing rule 6).
///
/// Release builds start with none: Pro comes only from the daemon's own verification of the stored
/// licence record (`crate::license::LicenseGate`, attached at boot). No environment variable, flag
/// or request can grant a feature. A `test-mode` build (QA and the e2e rigs) and unit tests are the
/// Pro product so Pro-gated routes are reachable without a signed licence; that set is compiled in,
/// not read from anywhere, and release builds cannot enable the feature.
pub fn initial_license_features() -> HashSet<String> {
    HashSet::new()
}

pub struct LlmDispatchClassifier {
    pub llm: Arc<dyn rightkit_agent_engine_core::llm::LlmClient>,
}

#[async_trait::async_trait]
impl DispatchClassifier for LlmDispatchClassifier {
    async fn classify(&self, task: &str) -> Result<ClassifierOutcome, String> {
        let messages = vec![
            TranscriptMessage::System {
                id: "dispatch-classifier-system".into(),
                created_at: "dispatch".into(),
                content: concat!(
                    "Classify whether a coding task should run direct or be decomposed by a ",
                    "conductor. Output only JSON: {\"complexity\":\"simple|complex\",",
                    "\"reason\":\"short rationale\"}. simple means a single agent turn should ",
                    "handle it; complex means multi-step, repo-wide, or decomposition-worthy."
                )
                .into(),
                pinned: true,
            },
            TranscriptMessage::User {
                id: "dispatch-classifier-user".into(),
                created_at: "dispatch".into(),
                content: task.to_string(),
                trust: None,
                pinned: false,
                attachments: Vec::new(),
            },
        ];
        let response = self.llm.complete(&messages).await?;
        parse_dispatch_classifier_response(&response.text)
    }
}

fn parse_dispatch_classifier_response(raw: &str) -> Result<ClassifierOutcome, String> {
    let json_text = extract_json_object(raw)
        .ok_or_else(|| "classifier response did not contain a JSON object".to_string())?;
    let value: serde_json::Value = serde_json::from_str(json_text)
        .map_err(|err| format!("classifier response was not valid JSON: {err}"))?;
    let complexity = match value
        .get("complexity")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "simple" => ClassifierComplexity::Simple,
        "complex" => ClassifierComplexity::Complex,
        other => {
            return Err(format!(
                "classifier complexity must be simple or complex, got `{other}`"
            ));
        }
    };
    let reason = value
        .get("reason")
        .and_then(|value| value.as_str())
        .unwrap_or("Classifier did not provide a rationale.")
        .trim()
        .to_string();
    Ok(ClassifierOutcome { complexity, reason })
}

fn extract_json_object(raw: &str) -> Option<&str> {
    let start = raw.find('{')?;
    let end = raw.rfind('}')?;
    (end >= start).then_some(&raw[start..=end])
}

// ── Helpers ───────────────────────────────────────────────────────────────────

pub fn record_subagent_transcript_artifact(
    state: &DaemonState,
    fork: &SubagentFork,
    success: bool,
) {
    let Some(parent) = state.get_session(&fork.parent_session_id) else {
        return;
    };
    let Some(child) = state.get_session(&fork.sub_session_id) else {
        return;
    };
    let transcript = lock_recover(&child.transcript, "session.transcript").clone();
    let transcript_json = serde_json::to_string(&transcript).unwrap_or_default();
    let artifact = rightkit_agent_engine_protocol::ArtifactRow {
        id: format!("subagent-transcript-{}", fork.sub_session_id),
        path: format!("session://{}/transcript", fork.sub_session_id),
        kind: "subagent_transcript".to_string(),
        content_hash: format!(
            "sha256:{}",
            rightkit_fs::digest::sha256_bytes(transcript_json.as_bytes())
        ),
        shippable: false,
        producer: fork.role.clone(),
        provenance: fork.sub_session_id.clone(),
        trust_label: "unreviewed".to_string(),
        verdict: None,
        approvals: Vec::new(),
        meta: fork.artifact_meta(success, transcript.len()).to_string(),
        created_at: now_iso(),
    };
    push_session_artifact(&parent, artifact);
}

pub fn instinct_guidance_block(state: &DaemonState) -> Option<String> {
    let rules = state.active_instinct_rules();
    let rule_refs = rules.iter().map(String::as_str).collect::<Vec<_>>();
    instinct_block_from_rules(&rule_refs)
}

/// The warning to show with a model switch: the live session's cached prefix is still warm and
/// the switch will not read it. `None` when the model stays the same, the session is not live, or
/// nothing is cached. An effort change keeps the prefix bytes (the effort travels in the request's
/// reasoning field), so only a model switch warns.
pub fn model_switch_cache_warning(
    state: &DaemonState,
    id: &str,
    new_model: &str,
) -> Option<String> {
    let live = state.get_session(id)?;
    if lock_recover(&live.model, "session.model").as_str() == new_model.trim() {
        return None;
    }
    let warmth = (*lock_recover(&live.cache_warmth, "session.cache_warmth"))?;
    warmth.switch_warning(std::time::Instant::now())
}

pub async fn update_session_model(
    state: &DaemonState,
    id: &str,
    model: &str,
) -> Result<bool, StatusCode> {
    update_session_route(state, id, model, None, None).await
}

/// True while a native route update cannot commit safely: a provider request
/// is in flight, a turn is admitted/running, or a user turn is queued in the
/// engine channel. Checked while holding `route_update_gate` so a queued
/// admission cannot slip between the check and the commit.
pub fn session_route_update_busy(live: &LiveSession) -> Option<&'static str> {
    if live
        .inference_active_requests
        .load(std::sync::atomic::Ordering::Acquire)
        > 0
    {
        return Some("provider request in flight");
    }
    if live.live_turn_handle.is_active() {
        return Some("turn in flight");
    }
    if live
        .pending_admissions
        .load(std::sync::atomic::Ordering::Acquire)
        > 0
    {
        return Some("admitted turn queued for engine");
    }
    // Admission paths that do not take the route gate (internal producers)
    // still occupy channel slots; a non-empty queue means an unconsumed turn.
    if live
        .msg_tx
        .as_ref()
        .is_some_and(|tx| tx.capacity() < crate::api::api_state::SESSION_MSG_CHANNEL_CAPACITY)
    {
        return Some("turn queued for engine");
    }
    None
}

/// Run the configured `PreModelSwitch` / `PostModelSwitch` hooks for a live session. Errors are
/// logged and never block the switch.
async fn run_model_switch_hooks(
    session: &LiveSession,
    event: &str,
    id: &str,
    from: &str,
    to: &str,
) {
    let report = session
        .hook_bus
        .run_event_hooks(
            event,
            id,
            Some(to),
            None,
            &[
                ("RIGHTKIT_HOOK_MODEL_FROM", from.to_string()),
                ("RIGHTKIT_HOOK_MODEL_TO", to.to_string()),
            ],
        )
        .await;
    for error in &report.errors {
        tracing::warn!(session_id = %id, %event, %error, "model switch hook error (non-blocking)");
    }
}

/// Switch a session's model, optionally pinning the provider route and the
/// reasoning effort. An explicit provider binds that configured/native route
/// exactly; without one the route is still inferred from the model name.
///
/// Ordering contract: the target route is fully validated before any live or
/// durable state changes. For a live session the update runs under
/// `route_update_gate`, refuses while a turn is admitted/active/queued, and
/// publishes live route fields only after the atomic durable write commits,
/// so memory and `config_json` can never diverge on the provider a request
/// actually uses.
pub async fn update_session_route(
    state: &DaemonState,
    id: &str,
    model: &str,
    provider_id: Option<&str>,
    effort: Option<&str>,
) -> Result<bool, StatusCode> {
    update_session_route_inner(state, id, Some(model), provider_id, effort).await
}

/// Effort-only sibling of [`update_session_route`] on the SAME authority,
/// `route_update_gate`, and atomic durable rewrite. It carries no
/// caller-supplied model or provider: the committed model and provider
/// identity are read inside the gate for a live session, or verbatim from
/// the stored `config_json` for a dormant one, so an effort change can
/// never re-resolve away a provider pin or overwrite a concurrently
/// committed model.
pub async fn update_session_effort(
    state: &DaemonState,
    id: &str,
    effort: &str,
) -> Result<bool, StatusCode> {
    update_session_route_inner(state, id, None, None, Some(effort)).await
}

async fn update_session_route_inner(
    state: &DaemonState,
    id: &str,
    model: Option<&str>,
    provider_id: Option<&str>,
    effort: Option<&str>,
) -> Result<bool, StatusCode> {
    // `preserve_route` is the effort-only form: model + provider identity
    // come from the session's own committed state, resolved under the gate
    // (live) or from the durable row (dormant) — never from a caller.
    let preserve_route = model.is_none();
    let mut model = model
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_default();
    if !preserve_route && model.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let provider_id = provider_id
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let effort = match effort.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => {
            normalize_effort(Some(value.to_string())).map_err(|_| StatusCode::BAD_REQUEST)?
        }
        None => None,
    };

    let live = state.get_session(id);
    let mut exists = live.is_some();
    let mut locked_to_settings = false;
    // Durable provider identity actually consumed by this update. An explicit
    // pin is written verbatim; a model-only update persists the provider the
    // resolution path consumed (or removes a stale pin when the route falls
    // back to the configured engine default, which has no durable identity).
    let mut durable_provider_id = provider_id.clone();

    // A dormant session still has a durable route authority: fetch the row so
    // the same qualified-route rejection and explicit-provider validation run
    // before the write, not after it.
    let dormant_row = if live.is_none() {
        match state.storage.clone() {
            Some(store) => {
                let id_for_lookup = id.to_string();
                tokio::task::spawn_blocking(move || {
                    store.blocking_lock().get_session(&id_for_lookup)
                })
                .await
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            }
            None => None,
        }
    } else {
        None
    };
    if let Some(row) = &dormant_row {
        exists = true;
        if row.parent_session_id.is_some() {
            locked_to_settings = true;
        } else {
            let cfg: serde_json::Value =
                serde_json::from_str(&row.config_json).unwrap_or(serde_json::Value::Null);
            if cfg
                .get("inferenceSelection")
                .is_some_and(|value| !value.is_null())
            {
                // Same rule as the live path: the consumer for this row is a
                // qualified route; a legacy model/provider write cannot be
                // committed to it safely.
                return Err(StatusCode::BAD_REQUEST);
            }
            if preserve_route {
                // Effort-only: carry the stored model and providerId
                // verbatim — re-resolving or clearing them here would let an
                // effort change silently rewrite the durable route.
                let stored_model = cfg
                    .get("model")
                    .and_then(|value| value.as_str())
                    .unwrap_or_default();
                if stored_model.is_empty() {
                    return Err(StatusCode::BAD_REQUEST);
                }
                model = stored_model.to_string();
                durable_provider_id = cfg
                    .get("providerId")
                    .and_then(|value| value.as_str())
                    .map(str::to_string);
            } else {
                if let Some(provider) = provider_id.as_deref() {
                    let workspace_config = rightkit_agent_config::ConfigLoader::new()
                        .load_files_for_workspace_granted(
                            FsPath::new(row.workspace_root.trim()),
                            crate::daemon_state::session_config_granted(id),
                        );
                    let known = workspace_config.provider_routes.contains_key(provider)
                        || rightkit_llm::agent_providers::find_provider(provider).is_some();
                    if !known {
                        return Err(StatusCode::BAD_REQUEST);
                    }
                }
                if provider_id.is_none() {
                    let workspace_config = rightkit_agent_config::ConfigLoader::new()
                        .load_files_for_workspace_granted(
                            FsPath::new(row.workspace_root.trim()),
                            crate::daemon_state::session_config_granted(id),
                        );
                    durable_provider_id =
                        state.resolved_provider_id_for_model(&workspace_config, &model);
                }
            }
        }
    }

    // ── Validate before effects ──────────────────────────────────────────
    // `next_route` is Some whenever the live session can consume a provider
    // route update; computing it here means an unresolvable explicit provider
    // is rejected before anything mutates.
    let _route_gate = match &live {
        Some(session) if !locked_to_settings => Some(session.route_update_gate.lock().await),
        _ => None,
    };
    let mut next_route: Option<crate::provider_client::ProviderRoute> = None;
    if let Some(session) = &live {
        if session.parent_session_id.is_some() {
            locked_to_settings = true;
        } else if lock_recover(&session.inference_selection, "session.inference_selection")
            .is_some()
        {
            // Qualified sessions consume `ResolvedInferenceRoute` through
            // `inference_route_tx`, never the shared ProviderRoute — a legacy
            // model/provider patch cannot be committed to that consumer, so
            // refuse it before effects instead of leaving state split-brained.
            return Err(StatusCode::BAD_REQUEST);
        } else {
            let workspace_config = rightkit_agent_config::ConfigLoader::new()
                .load_files_for_workspace_granted(
                    FsPath::new(session.workspace_root.trim()),
                    crate::daemon_state::session_config_granted(id),
                );
            if preserve_route {
                // Effort-only: read the committed model and provider pin
                // under the route gate. A pre-gate read could clobber a
                // concurrent /model commit, and re-deriving the provider
                // would drop an existing pin.
                model = lock_recover(&session.model, "session.model").clone();
                if model.is_empty() {
                    return Err(StatusCode::BAD_REQUEST);
                }
                durable_provider_id =
                    lock_recover(&session.provider_id, "session.provider_id").clone();
            }
            if let Some(route) = &session.model_route {
                let (engine_cfg, inherited_fallbacks, current_effort) = {
                    let current = lock_recover(route, "session.model_route");
                    let engine_cfg = state.engine_cfg.clone().unwrap_or_else(|| EngineConfig {
                        api_key: current.api_key.clone(),
                        model_id: current.model_id.clone(),
                        base_url: current.base_url.clone(),
                        fallback_models: current.fallback_models.clone(),
                    });
                    (
                        engine_cfg,
                        current.fallback_models.clone(),
                        current.effort.clone(),
                    )
                };
                let next_effort = effort
                    .clone()
                    .or(current_effort)
                    .or_else(|| lock_recover(&session.effort, "session.effort").clone());
                // For an effort-only update the preserved provider identity
                // is the route's provider: resolving it explicitly keeps the
                // live route on the same provider instead of re-deriving one
                // from the model name.
                let route_provider = if preserve_route {
                    durable_provider_id.as_deref()
                } else {
                    provider_id.as_deref()
                };
                let mut resolved = match route_provider {
                    Some(provider) => state
                        .explicit_provider_route(
                            &workspace_config,
                            provider,
                            &model,
                            RouteOverrides {
                                effort: next_effort,
                                thinking_budget_tokens: session.thinking_budget_tokens,
                                disable_thinking: session.disable_thinking,
                            },
                        )
                        .ok_or(StatusCode::BAD_REQUEST)?,
                    None => state.provider_route_for_model(
                        &workspace_config,
                        &model,
                        &engine_cfg,
                        next_effort,
                        session.thinking_budget_tokens,
                        session.disable_thinking,
                    ),
                };
                if route_provider.is_none() && !inherited_fallbacks.is_empty() {
                    resolved.fallback_models = inherited_fallbacks;
                }
                if provider_id.is_none() && !preserve_route {
                    durable_provider_id =
                        state.resolved_provider_id_for_model(&workspace_config, &model);
                }
                next_route = Some(resolved);
            } else if let Some(provider) = provider_id.as_deref() {
                // No live route/engine to validate against: still reject an
                // unknown explicit provider instead of silently persisting a
                // pin nothing can serve.
                let known = workspace_config.provider_routes.contains_key(provider)
                    || rightkit_llm::agent_providers::find_provider(provider).is_some();
                if !known {
                    return Err(StatusCode::BAD_REQUEST);
                }
            }
        }
    }

    // ── Busy refusal, then durable-first commit under the route gate ────
    // The gate serializes against prompt admission: it is held from the busy
    // check through the durable write AND the live publish, so no turn can be
    // admitted between the commit decision and its persistence — a turn
    // admitted after the gate releases provably runs on the committed route.
    // Live fields are published only AFTER the atomic durable write succeeds,
    // so concurrent snapshot/footer/API reads can never observe a route that
    // was never committed.
    if let Some(session) = &live {
        if _route_gate.is_some() {
            if let Some(reason) = session_route_update_busy(session) {
                tracing::info!(session_id = %id, %reason, "route update refused while session busy");
                return Err(StatusCode::CONFLICT);
            }
        }
    }

    // A model switch on a live session tells the `PreModelSwitch` hooks (notify only; an
    // effort-only update keeps the model, so it is not a switch).
    let switch_from = match &live {
        Some(session) if !preserve_route && _route_gate.is_some() => {
            let from = lock_recover(&session.model, "session.model").clone();
            // A request that names the model it already runs on (an effort-only PATCH sent
            // with the current model) is not a switch.
            if from == model {
                None
            } else {
                run_model_switch_hooks(session, "PreModelSwitch", id, &from, &model).await;
                Some(from)
            }
        }
        _ => None,
    };

    // ── Atomic durable commit ────────────────────────────────────────────
    // The durable write records the effort actually committed to the live
    // route (resolved `next_route.effort`); a dormant update keeps the stored
    // value when the request carried none.
    let effective_effort = next_route
        .as_ref()
        .map(|resolved| resolved.effort.clone())
        .unwrap_or_else(|| effort.clone());
    // The effort value actually written to config_json: the requested/
    // resolved effort, or the stored effort the row preserved when the
    // request omitted one. Live effort is published from this so memory can
    // never drift from the durable value.
    let mut persisted_effort: Option<String> = None;
    let mut storage_failed = false;
    if let Some(store) = state.storage.clone() {
        let id_for_lookup = id.to_string();
        let model_for_storage = model.clone();
        let provider_for_storage = durable_provider_id.clone();
        let effort_for_storage = effective_effort.clone();
        let now = now_iso();
        let storage_outcome = tokio::task::spawn_blocking(move || {
            let s = store.blocking_lock();
            let Some(session) = s.get_session(&id_for_lookup)? else {
                return Ok((false, false, None));
            };
            if session.parent_session_id.is_some() {
                return Ok((true, true, None));
            }
            // One config_json rewrite: model + providerId + effort move
            // together so a partial write can never pin a model to a stale
            // provider. For a dormant session, effort=None preserves the
            // stored value; the live path always passes the effective effort.
            let persisted_effort = match effort_for_storage.as_deref() {
                Some(effort) => Some(effort.to_string()),
                None => serde_json::from_str::<serde_json::Value>(&session.config_json)
                    .ok()
                    .and_then(|cfg| {
                        cfg.get("effort")
                            .and_then(|value| value.as_str())
                            .map(str::to_string)
                    }),
            };
            s.update_session_route(
                &id_for_lookup,
                &model_for_storage,
                provider_for_storage.as_deref(),
                persisted_effort.as_deref(),
                &now,
            )?;
            Ok::<(bool, bool, Option<String>), rightkit_agent_engine_storage::StorageError>((
                true,
                false,
                persisted_effort,
            ))
        })
        .await;
        match storage_outcome {
            Ok(Ok((storage_updated, storage_locked, effort_written))) => {
                exists |= storage_updated;
                locked_to_settings |= storage_locked;
                persisted_effort = effort_written;
                // A live-only update cannot claim durable success when its row vanished.
                storage_failed |= live.is_some() && !storage_updated;
            }
            Ok(Err(e)) => {
                tracing::warn!(session_id = %id, error = %e, "update_session_route persist failed");
                storage_failed = true;
            }
            Err(_) => {
                storage_failed = true;
            }
        }
    }
    if storage_failed || locked_to_settings {
        // Nothing durable committed (or the durable row is settings-locked):
        // live state was never touched, so memory and storage cannot diverge.
        if locked_to_settings {
            return Err(StatusCode::CONFLICT);
        }
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    }

    // ── Live publish — gate still held, durable write already committed ──
    let mut applied_live = false;
    if let Some(session) = &live {
        if _route_gate.is_some() {
            // Snapshot readers retain this guard across the route tuple.
            // Keep it until every published field reflects the durable row.
            let mut model_guard = lock_recover(&session.model, "session.model");
            *model_guard = model.clone();
            if let (Some(route_cell), Some(resolved)) = (&session.model_route, &next_route) {
                *lock_recover(route_cell, "session.model_route") = resolved.clone();
            }
            // Publish the effort actually persisted; when storage is absent
            // only overwrite when an effort was resolved/requested.
            if state.storage.is_some() {
                *lock_recover(&session.effort, "session.effort") = persisted_effort.clone();
            } else if effective_effort.is_some() {
                *lock_recover(&session.effort, "session.effort") = effective_effort.clone();
            }
            *lock_recover(&session.provider_id, "session.provider_id") =
                durable_provider_id.clone();
            drop(model_guard);
            applied_live = next_route.is_some();
        }
    }

    if let (Some(session), Some(from), true) = (&live, &switch_from, applied_live) {
        run_model_switch_hooks(session, "PostModelSwitch", id, from, &model).await;
    }

    if applied_live {
        if let Some(session) = &live {
            let capacity_model = next_route
                .as_ref()
                .map(|resolved| resolved.model_id.as_str())
                .unwrap_or(model.as_str());
            if let Some(compaction_policy_tx) = &session.compaction_policy_tx {
                if compaction_policy_tx
                    .send(crate::provider_client::compaction_policy_for_model(
                        capacity_model,
                    ))
                    .is_err()
                {
                    tracing::warn!(session_id = %id, "active engine dropped compaction-policy channel");
                }
            }
        }
    }
    if !exists {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(applied_live)
}
