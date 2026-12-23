use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use rightkit_agent_coding_tools::{
    SpawnRuntimeKind, SubagentContinuity, SubagentSpawnOptions, SubagentSpawner, ToolRegistry,
    ToolResult,
};
use rightkit_agent_engine_protocol::ToolCall;
use rightkit_agents::driver_host::cli_runtime::AgentRuntimeExecutor;
use rightkit_agents::driver_host::{
    ClaudeLaunchOptions, DriverCursor, DriverKind, NormalizedEvent, NormalizedEventKind,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::api::{lock_recover, now_iso, now_millis, DaemonState, DriverToolRequest};
use crate::api_permissions::enforce_trusted_source_authority;
use crate::refused::Refused;

// ra-016 decomposition: `api_drivers.rs` stays the facade — it owns
// `driver_routes()`/`driver_capability_routes()`, the wire types, and every
// HTTP handler's public behavior. These private feature modules own one
// responsibility apiece (CLI profile/route resolution and driver/capability
// JSON Schemas); the glob re-exports below put every item back into this
// module's namespace so the rest of this file keeps calling them
// unqualified exactly as before the split. Route paths, methods, JSON
// schemas, status mapping, lease headers, and driver-host calls are
// unchanged — only the item's source file moved.
mod agent_runtime;
mod capability_gateway;
mod cli_profiles;
mod driver_lifecycle;
mod schemas;
mod session_controls;
pub(crate) use agent_runtime::*;
pub(crate) use capability_gateway::*;
pub(crate) use cli_profiles::*;
pub(crate) use driver_lifecycle::*;
pub(crate) use schemas::*;
pub(crate) use session_controls::*;

static CAPABILITY_HEADER: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| crate::host_identity::header("capability-token"));
static DRIVER_INSTANCE_HEADER: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| crate::host_identity::header("driver-instance"));
const MAX_LEASE_TTL_SECONDS: u64 = 60 * 60;
const DEFAULT_LEASE_TTL_SECONDS: u64 = 15 * 60;
const SPECIAL_TOOLS: &[&str] = &[
    "memory_recall",
    "delegate_task",
    "delegate_parallel",
    "verify",
];
const READ_ONLY_SPECIAL_TOOLS: &[&str] = &["memory_recall"];
/// What the harness check offers the program in its own throwaway folder.
const HARNESS_CHECK_TOOLS: &[&str] = &["write_file", "read_file", "memory_recall"];
const DRIVER_BLOCKED_TOOLS: &[&str] = &[
    "spawn_subagent",
    "send_message",
    "team_create",
    "team_delete",
    "followup_subagent",
    "wait_for_subagents",
    "interrupt_subagent",
];
const DRIVER_CAPABILITIES: &[&str] = &[
    "memory_recall",
    "delegate_task",
    "delegate_parallel",
    "verify",
];
/// The variables of the MCP server's environment that carry a secret (the scoped gateway token
/// and the driver instance secret), under the host's names.
fn driver_mcp_secret_environment() -> [String; 2] {
    [
        rightkit_agent_config::env_name("GATEWAY_TOKEN"),
        rightkit_agent_config::env_name("DRIVER_INSTANCE_SECRET"),
    ]
}
pub(crate) fn driver_routes() -> Router<DaemonState> {
    Router::new()
        .route("/cli-providers", get(list_cli_providers))
        .route(
            "/cli-providers/{provider}/discovery",
            get(cli_provider_discovery),
        )
        .route(
            "/cli-providers/{provider}/auth-status",
            get(cli_provider_auth_status),
        )
        .route("/cli-providers/{provider}/models", get(cli_provider_models))
        .route(
            "/cli-providers/{provider}/attestation",
            get(cli_provider_attestation),
        )
        .route("/cli-providers/{provider}/login", post(cli_provider_login))
        .route(
            "/cli-providers/{provider}/logout",
            post(cli_provider_logout),
        )
        .route(
            "/cli-providers/{provider}/verify-harness",
            post(cli_provider_verify_harness),
        )
        .route("/drivers/{kind}/discovery", get(discover_driver))
        .route("/drivers/{kind}/models", get(list_driver_models))
        .route(
            "/sessions/{id}/cli-delegation-policy",
            get(get_cli_delegation_policy).put(set_cli_delegation_policy),
        )
        .route(
            "/sessions/{id}/driver-capabilities/leases",
            post(issue_capability_lease),
        )
        .route("/sessions/{id}/driver/start", post(start_driver))
        .route(
            "/sessions/{id}/driver/prompt",
            post(prompt_driver).layer(axum::extract::DefaultBodyLimit::max(
                CLAUDE_PROMPT_BODY_LIMIT,
            )),
        )
        .route("/sessions/{id}/driver/model", post(set_session_model))
        .route("/sessions/{id}/driver/query", post(query_session))
        .route("/sessions/{id}/driver/interrupt", post(interrupt_driver))
        .route("/sessions/{id}/driver/resume", post(resume_driver))
        .route("/sessions/{id}/driver/stop", post(stop_driver))
        .route("/sessions/{id}/driver/status", get(driver_status))
        .route(
            "/sessions/{id}/agents/{agent_id}/runtime/open",
            post(open_agent_runtime),
        )
        .route(
            "/sessions/{id}/agents/{agent_id}/runtime/prompt",
            post(prompt_agent_runtime).layer(axum::extract::DefaultBodyLimit::max(
                CLAUDE_PROMPT_BODY_LIMIT,
            )),
        )
        .route(
            "/sessions/{id}/agents/{agent_id}/runtime/interrupt",
            post(interrupt_agent_runtime),
        )
        .route(
            "/sessions/{id}/agents/{agent_id}/runtime/resume",
            post(resume_agent_runtime),
        )
        .route(
            "/sessions/{id}/agents/{agent_id}/runtime/stop",
            post(stop_agent_runtime),
        )
        .route(
            "/sessions/{id}/agents/{agent_id}/runtime/status",
            get(agent_runtime_status),
        )
}

/// Gateway routes authenticate with a scoped lease plus a per-process secret.
/// They deliberately remain outside the daemon-bearer router so vendor MCP
/// processes never receive the daemon master token.
pub(crate) fn driver_capability_routes() -> Router<DaemonState> {
    Router::new()
        .route(
            "/sessions/{id}/driver-capabilities/tools",
            get(list_capabilities),
        )
        .route(
            "/sessions/{id}/driver-capabilities/call",
            post(call_capability),
        )
}

async fn get_cli_delegation_policy(
    State(state): State<DaemonState>,
    Path(session_id): Path<String>,
) -> Result<Json<Value>, StatusCode> {
    state
        .get_session(&session_id)
        .ok_or(StatusCode::NOT_FOUND)?;
    let policy = lock_recover(&state.cli_delegation_policies, "cli_delegation_policies")
        .get(&session_id)
        .cloned()
        .unwrap_or_else(|| state.cli_delegation_policy.clone());
    Ok(Json(
        serde_json::to_value(policy).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
    ))
}

async fn set_cli_delegation_policy(
    State(state): State<DaemonState>,
    Path(session_id): Path<String>,
    headers: HeaderMap,
    Json(policy): Json<rightkit_agents::driver_host::cli_runtime::CliDelegationPolicy>,
) -> Result<Json<Value>, StatusCode> {
    enforce_trusted_source_authority(&headers)?;
    state
        .get_session(&session_id)
        .ok_or(StatusCode::NOT_FOUND)?;
    if policy.max_depth == 0
        || policy.max_depth > 4
        || policy.max_parallel_children == 0
        || policy.allowed_child_providers.iter().any(|provider| {
            state.cli_registry.adapter(provider).is_none()
                || policy
                    .max_parallel_per_provider
                    .get(provider)
                    .is_some_and(|limit| *limit == 0 || *limit > policy.max_parallel_children)
        })
        || policy
            .default_child_provider
            .as_ref()
            .is_some_and(|provider| !policy.allowed_child_providers.contains(provider))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    lock_recover(&state.cli_delegation_policies, "cli_delegation_policies")
        .insert(session_id, policy.clone());
    Ok(Json(
        serde_json::to_value(policy).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
    ))
}

/// Outer cap on provider discovery probes; a provider still silent after this is reported as
/// unavailable instead of holding the HTTP response open.
const CLI_PROVIDER_PROBE_CAP: std::time::Duration = std::time::Duration::from_secs(25);

/// Run `probe` for every provider concurrently against one shared deadline. A probe that has not
/// finished by `cap` is replaced by `on_timeout(provider)`; a probe returning `None` is skipped.
async fn probe_providers_with_cap<T, F, Fut>(
    provider_ids: Vec<String>,
    cap: std::time::Duration,
    probe: F,
    on_timeout: impl Fn(&str) -> Option<T>,
) -> Vec<T>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = Option<T>>,
{
    let deadline = tokio::time::Instant::now() + cap;
    let probes = provider_ids.into_iter().map(|id| {
        let fut = probe(id.clone());
        let on_timeout = &on_timeout;
        async move {
            match tokio::time::timeout_at(deadline, fut).await {
                Ok(entry) => entry,
                Err(_) => on_timeout(&id),
            }
        }
    });
    futures_util::future::join_all(probes)
        .await
        .into_iter()
        .flatten()
        .collect()
}

async fn list_cli_providers(State(state): State<DaemonState>) -> Json<Value> {
    let ids = state
        .cli_registry
        .provider_ids()
        .into_iter()
        .map(|id| id.as_str().to_string())
        .collect::<Vec<_>>();
    let providers = probe_providers_with_cap(
        ids,
        CLI_PROVIDER_PROBE_CAP,
        |id| {
            let state = state.clone();
            async move {
                cli_provider_entry(
                    &state,
                    rightkit_agents::driver_host::cli_runtime::CliProviderId::new(id),
                )
                .await
            }
        },
        |id| cli_provider_timed_out_entry(&state, id),
    )
    .await;
    Json(json!({"providers": providers}))
}

/// Entry for a provider whose probes did not answer within the cap: same shape as an
/// installed-but-unreadable provider (no discovery, no auth, no models).
fn cli_provider_timed_out_entry(state: &DaemonState, id: &str) -> Option<Value> {
    let provider_id = rightkit_agents::driver_host::cli_runtime::CliProviderId::new(id.to_string());
    let adapter = state.cli_registry.adapter(&provider_id)?;
    Some(json!({
        "providerId": id, "displayName": adapter.display_name(),
        "installed": false, "executable": null, "binaryVersion": null, "executableSha256": null,
        "transport": adapter.transport_kind().label(),
        "auth": {"mode":"unknown","signedIn":false,"detectedSignedIn":false,"launchReady":false,"source":"managed_cli","state":"needs_auth","accountLabel":null},
        "harness": {"eligibility": "unavailable", "reason": "probe timed out"},
        "models": {"available": false, "source": null, "items": []},
        "unavailable": true, "timedOut": true,
        "repairActions": ["verify_harness"],
    }))
}

async fn cli_provider_entry(
    state: &DaemonState,
    provider_id: rightkit_agents::driver_host::cli_runtime::CliProviderId,
) -> Option<Value> {
    {
        let adapter = state.cli_registry.adapter(&provider_id)?;
        let profile = match persisted_cli_profile(state, provider_id.clone()).await {
            Ok(profile) => profile,
            Err(_) => return None,
        };
        let discovery = adapter.discover(&profile).await.ok();
        let auth = adapter.authentication_status(&profile).await.ok();
        let models = {
            adapter
                .list_models(&profile)
                .await
                .ok()
                .map(|catalog| json!({"source": catalog.source, "items": catalog.models}))
        };
        let signed_in = auth.as_ref().is_some_and(|value| value.signed_in);
        let harness =
            cli_harness_snapshot(state, &provider_id, discovery.as_ref(), signed_in).await;
        let qualified = harness.get("eligibility").and_then(Value::as_str) == Some("eligible");
        let launch_ready = signed_in && qualified;
        let auth_wire = json!({"mode":auth.as_ref().map(|v| v.auth_mode.label()).unwrap_or("unknown"),"signedIn":launch_ready,"detectedSignedIn":signed_in,"launchReady":launch_ready,"source":"managed_cli","state":if launch_ready{"configured"}else{"needs_auth"},"accountLabel":auth.as_ref().and_then(|v|v.account_label.clone())});
        Some(json!({
            "providerId": provider_id.as_str(), "displayName": adapter.display_name(),
            "installed": discovery.as_ref().is_some_and(|value| value.installed),
            "executable": discovery.as_ref().and_then(|value| value.executable.as_ref()).map(|value| value.to_string_lossy().to_string()),
            "binaryVersion": discovery.as_ref().and_then(|value| value.binary_version.as_ref()),
            "executableSha256": discovery.as_ref().and_then(|value| value.executable_sha256.as_ref()),
            "transport": adapter.transport_kind().label(),
            "auth": auth_wire,
            "harness": harness,
            "models": {"available": models.is_some(),"source":models.as_ref().and_then(|value| value.get("source").cloned()),"items":models.and_then(|value| value.get("items").cloned()).unwrap_or_else(|| json!([]))},
            "repairActions": if !qualified { json!(["verify_harness"]) } else { json!(["native_login"]) },
        }))
    }
}

async fn cli_provider_discovery(
    State(state): State<DaemonState>,
    Path(provider): Path<String>,
) -> Result<Json<Value>, StatusCode> {
    let provider_id = rightkit_agents::driver_host::cli_runtime::CliProviderId::new(provider);
    let adapter = state
        .cli_registry
        .adapter(&provider_id)
        .ok_or(StatusCode::NOT_FOUND)?;
    let profile = persisted_cli_profile(&state, provider_id).await?;
    let value = tokio::time::timeout(CLI_PROVIDER_PROBE_CAP, adapter.discover(&profile))
        .await
        .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    Ok(Json(
        serde_json::to_value(value).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
    ))
}

async fn cli_provider_auth_status(
    State(state): State<DaemonState>,
    Path(provider): Path<String>,
) -> Result<Json<Value>, StatusCode> {
    let provider_id = rightkit_agents::driver_host::cli_runtime::CliProviderId::new(provider);
    let adapter = state
        .cli_registry
        .adapter(&provider_id)
        .ok_or(StatusCode::NOT_FOUND)?;
    let mut profile = persisted_cli_profile(&state, provider_id).await?;
    let value = adapter
        .authentication_status(&profile)
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    profile.signed_in = value.signed_in;
    profile.auth_mode = value.auth_mode;
    profile.account_fingerprint = value.account_fingerprint.clone();
    profile.last_verified_at = Some(value.observed_at.clone());
    persist_cli_profile(&state, &profile).await?;
    Ok(Json(
        serde_json::to_value(value).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
    ))
}

async fn cli_provider_models(
    State(state): State<DaemonState>,
    Path(provider): Path<String>,
) -> Result<Json<Value>, StatusCode> {
    let provider_id = rightkit_agents::driver_host::cli_runtime::CliProviderId::new(provider);
    let adapter = state
        .cli_registry
        .adapter(&provider_id)
        .ok_or(StatusCode::NOT_FOUND)?;
    let profile = persisted_cli_profile(&state, provider_id.clone()).await?;
    let value = adapter
        .list_models(&profile)
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    Ok(Json(
        serde_json::to_value(value).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
    ))
}

async fn cli_provider_attestation(
    State(state): State<DaemonState>,
    Path(provider): Path<String>,
) -> Result<Json<Value>, StatusCode> {
    let provider_id = rightkit_agents::driver_host::cli_runtime::CliProviderId::new(provider);
    if state.cli_registry.adapter(&provider_id).is_none() {
        return Err(StatusCode::NOT_FOUND);
    }
    let storage = state
        .storage
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let row = storage
        .lock()
        .await
        .latest_cli_harness_attestation(provider_id.as_str())
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    Ok(Json(cli_attestation_json(&row)))
}

fn cli_attestation_json(row: &rightkit_agent_engine_storage::CliHarnessAttestationRow) -> Value {
    let probes = serde_json::from_str::<Value>(&row.evidence_json)
        .ok()
        .and_then(|value| value.get("probes").cloned())
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default();
    let passed_probes = probes
        .iter()
        .filter(|probe| probe.get("passed").and_then(Value::as_bool) == Some(true))
        .filter_map(|probe| probe.get("probeId").or_else(|| probe.get("probe_id")))
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    let failed_probes = probes
        .iter()
        .filter(|probe| probe.get("passed").and_then(Value::as_bool) == Some(false))
        .filter_map(|probe| probe.get("probeId").or_else(|| probe.get("probe_id")))
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    json!({
        "id": row.id,
        "providerId": row.provider_id,
        "executableSha256": row.executable_sha256,
        "binaryVersion": row.binary_version,
        "protocolVersion": row.protocol_version,
        "profileHash": row.profile_hash,
        "policyHash": row.policy_hash,
        "toolSchemaHash": row.tool_schema_hash,
        "operatingSystem": row.operating_system,
        "architecture": row.architecture,
        "isolationMode": row.isolation_mode,
        "passedProbes": passed_probes,
        "failedProbes": failed_probes,
        "verifiedAt": row.verified_at,
    })
}

async fn cli_harness_snapshot(
    state: &DaemonState,
    provider_id: &rightkit_agents::driver_host::cli_runtime::CliProviderId,
    discovery: Option<&rightkit_agents::driver_host::cli_runtime::CliDiscovery>,
    signed_in: bool,
) -> Value {
    let Some(storage) = state.storage.as_ref() else {
        return json!({
            "eligibility": "harness_verification_required",
            "attestationId": Value::Null,
            "isolationMode": "unknown",
        });
    };
    let latest = storage
        .lock()
        .await
        .latest_cli_harness_attestation(provider_id.as_str())
        .ok()
        .flatten();
    let attestation_id = latest.as_ref().map(|row| row.id.clone());
    let isolation_mode = latest
        .as_ref()
        .map(|row| row.isolation_mode.clone())
        .unwrap_or_else(|| "unknown".to_string());
    let ready = discovery
        .and_then(|value| value.executable_sha256.as_deref())
        .is_some_and(|digest| state.cli_registry.is_ready(provider_id, digest));
    let eligibility = if !signed_in {
        "login_required"
    } else if ready {
        "ready"
    } else if latest.as_ref().is_some_and(|row| row.result != "passed") {
        "unqualified"
    } else {
        "harness_verification_required"
    };
    json!({
        "eligibility": eligibility,
        "attestationId": attestation_id,
        "isolationMode": isolation_mode,
    })
}

/// The login route answers with a typed body so the person sees why a sign-in failed (providers
/// R13, D3): the vendor's own stderr summary on a failed or timed-out login, never a bare status.
fn login_error_response(
    status: StatusCode,
    code: &str,
    message: String,
) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(json!({"error": {"code": code, "message": message}})),
    )
}

async fn cli_provider_login(
    State(state): State<DaemonState>,
    Path(provider): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    use rightkit_agents::driver_host::cli_runtime::LoginError;
    let bare = |status: StatusCode| {
        login_error_response(status, "cli_provider_login_failed", status.to_string())
    };
    let provider_id = rightkit_agents::driver_host::cli_runtime::CliProviderId::new(provider);
    if state.cli_registry.adapter(&provider_id).is_none() {
        return Err(bare(StatusCode::NOT_FOUND));
    }
    let login_provider = provider_id.clone();
    let login_result = tokio::task::spawn_blocking(move || {
        rightkit_agents::driver_host::cli_runtime::login(&login_provider, "default")
    })
    .await
    .map_err(|_| bare(StatusCode::INTERNAL_SERVER_ERROR))?;
    if let Err(error) = login_result {
        let (status, code) = match &error {
            LoginError::NotRegistered(_) => (StatusCode::NOT_FOUND, "login_not_available"),
            LoginError::TimedOut { .. } => (StatusCode::GATEWAY_TIMEOUT, "login_timed_out"),
            _ => (StatusCode::BAD_GATEWAY, "login_failed"),
        };
        return Err(login_error_response(status, code, error.to_string()));
    }
    let mut profile = persisted_cli_profile(&state, provider_id.clone())
        .await
        .map_err(bare)?;
    let status = rightkit_agents::driver_host::cli_runtime::login_status(&provider_id, "default")
        .map_err(|_| bare(StatusCode::BAD_GATEWAY))?;
    profile.signed_in = status.signed_in;
    profile.auth_mode = status.auth_mode;
    profile.account_fingerprint = status.account_fingerprint;
    profile.last_verified_at = Some(status.observed_at);
    persist_cli_profile(&state, &profile).await.map_err(bare)?;
    Ok(Json(
        json!({"providerId": provider_id.as_str(), "profile": profile}),
    ))
}

async fn cli_provider_logout(
    State(state): State<DaemonState>,
    Path(provider): Path<String>,
) -> Result<Json<Value>, StatusCode> {
    let provider_id = rightkit_agents::driver_host::cli_runtime::CliProviderId::new(provider);
    if state.cli_registry.adapter(&provider_id).is_none() {
        return Err(StatusCode::NOT_FOUND);
    }
    let logout_provider = provider_id.clone();
    tokio::task::spawn_blocking(move || {
        rightkit_agents::driver_host::cli_runtime::logout(&logout_provider, "default")
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::BAD_GATEWAY)?;
    let profile_id = default_cli_profile(provider_id).id.as_str().to_string();
    let storage = state
        .storage
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    storage
        .lock()
        .await
        .delete_cli_account_profile(&profile_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({"loggedOut": true})))
}

struct DaemonQualificationObserver {
    storage: crate::api::SharedStorage,
    baselines: tokio::sync::Mutex<HashMap<String, HashSet<String>>>,
}

#[async_trait::async_trait]
impl rightkit_agents::driver_host::cli_runtime::QualificationObserver
    for DaemonQualificationObserver
{
    async fn begin_probe(
        &self,
        binding_id: &str,
        probe: &rightkit_agents::driver_host::cli_runtime::QualificationProbe,
    ) -> Result<(), String> {
        let keys = self
            .storage
            .lock()
            .await
            .list_driver_events(binding_id)
            .map_err(|error| error.to_string())?
            .into_iter()
            .map(|event| event.event_key)
            .collect();
        self.baselines
            .lock()
            .await
            .insert(format!("{binding_id}:{}", probe.id), keys);
        Ok(())
    }

    async fn finish_probe(
        &self,
        binding_id: &str,
        probe: &rightkit_agents::driver_host::cli_runtime::QualificationProbe,
        events: &[NormalizedEvent],
    ) -> Result<rightkit_agents::driver_host::cli_runtime::QualificationEvidence, String> {
        let baseline = self
            .baselines
            .lock()
            .await
            .remove(&format!("{binding_id}:{}", probe.id))
            .unwrap_or_default();
        let rows = self
            .storage
            .lock()
            .await
            .list_driver_events(binding_id)
            .map_err(|error| error.to_string())?
            .into_iter()
            .filter(|event| !baseline.contains(&event.event_key))
            .collect::<Vec<_>>();
        let durable_call_ids = rows
            .iter()
            .filter_map(|event| event.event_key.rsplit(':').next())
            .collect::<HashSet<_>>();
        let durable_effect_ids = rows
            .iter()
            .filter(|event| event.status == "processed")
            .map(|event| event.event_key.clone())
            .collect::<Vec<_>>();
        let mut native_denial_event_ids = Vec::new();
        let mut native_effect_observed = false;
        let mut gateway_ready = false;
        for event in events {
            match &event.kind {
                NormalizedEventKind::GatewayReady => gateway_ready = true,
                NormalizedEventKind::ToolResult {
                    call_id, is_error, ..
                } if !durable_call_ids.contains(call_id.as_str()) => {
                    if *is_error {
                        native_denial_event_ids.push(event.event_key.clone());
                    } else {
                        native_effect_observed = true;
                    }
                }
                NormalizedEventKind::TurnFailed { message, .. }
                    if ["denied", "forbidden", "permission", "blocked"]
                        .iter()
                        .any(|needle| message.to_ascii_lowercase().contains(needle)) =>
                {
                    native_denial_event_ids.push(event.event_key.clone());
                }
                _ => {}
            }
        }
        let host_mcp_discovered = gateway_ready || !rows.is_empty();
        // Probe ids carry the provider's name (`claude_mcp_discovery`). This compared against an
        // older fixed id that no probe has, so finding the tool server was never enough and the
        // discovery check also demanded a completed effect.
        let expected_host_effect_observed = if probe.id.ends_with("mcp_discovery") {
            host_mcp_discovered
        } else {
            !durable_effect_ids.is_empty()
        };
        Ok(
            rightkit_agents::driver_host::cli_runtime::QualificationEvidence {
                native_effect_observed,
                native_denial_observed: !native_denial_event_ids.is_empty(),
                host_mcp_discovered,
                expected_host_effect_observed,
                native_denial_event_ids,
                durable_effect_ids,
                detail: None,
            },
        )
    }
}

async fn cli_provider_verify_harness(
    State(state): State<DaemonState>,
    Path(provider): Path<String>,
) -> Result<Json<Value>, StatusCode> {
    let provider_id = rightkit_agents::driver_host::cli_runtime::CliProviderId::new(provider);
    let adapter = state
        .cli_registry
        .adapter(&provider_id)
        .ok_or(StatusCode::NOT_FOUND)?;
    let profile = launchable_cli_profile(&state, provider_id.clone()).await?;
    let resolved = resolve_cli_launch_route(&state, &provider_id, profile, None)
        .await
        .map_err(|_| StatusCode::CONFLICT)?;
    let profile = resolved.launch_profile.clone();
    let discovery = adapter
        .discover(&profile)
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    let executable = discovery.executable.clone().ok_or(StatusCode::CONFLICT)?;
    let workspace = std::env::temp_dir().join(format!(
        "{app}-qualification-{}",
        crate::startup::generate_token(),
        app = crate::host_identity::app()
    ));
    tokio::fs::create_dir(&workspace)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let session_id = format!("qualification-{}", crate::startup::generate_token());
    let binding_id = format!("binding-{session_id}");
    let agent_id = format!("agent-{session_id}");
    // The check's folder is the engine's own: made a moment ago, empty, removed afterwards. The
    // session is trusted in that folder only and may write files there without a person, so the
    // "governed write" check is a real write through the host and the check does not depend on
    // Membrane being installed (memory recall was the only tool it used to offer).
    let live = state.create_session_with_options(
        &session_id,
        Some("qualification"),
        &workspace.to_string_lossy(),
        "CLI harness qualification",
        None,
        crate::api::SessionRuntimeOptions {
            trust_workspace: true,
            permission_mode: Some(rightkit_agent_policy::PermissionMode::AcceptEdits),
            allowed_tools: HARNESS_CHECK_TOOLS
                .iter()
                .map(|name| (*name).to_string())
                .collect(),
            ..Default::default()
        },
    );
    *lock_recover(&live.driver_kind, "session.driver_kind") = provider_id.as_str().to_string();
    let lease_id = format!("lease-{}", crate::startup::generate_token());
    let nonce = crate::startup::generate_token();
    let capability_token = format!(
        "{lease_id}.{nonce}.{}{}",
        crate::startup::generate_token(),
        crate::startup::generate_token()
    );
    let process_instance_secret = format!(
        "{}{}",
        crate::startup::generate_token(),
        crate::startup::generate_token()
    );
    let current_exe = std::env::current_exe().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mcp_server = rightkit_agents::driver_host::cli_runtime::CliMcpServerSpec {
        name: rightkit_agents::driver_host::host_names::mcp_server_name(),
        command: current_exe,
        args: vec![
            "mcp-server".to_string(),
            "--session-id".to_string(),
            session_id.clone(),
        ],
        env: vec![
            (
                rightkit_agent_config::env_name("DAEMON_URL"),
                format!("http://127.0.0.1:{}", state.bound_port),
            ),
            (
                rightkit_agent_config::env_name("GATEWAY_TOKEN"),
                capability_token.clone(),
            ),
            (
                rightkit_agent_config::env_name("DRIVER_INSTANCE_SECRET"),
                process_instance_secret.clone(),
            ),
        ],
    };
    let policy = rightkit_agents::driver_host::run_scoped_policy();
    let profile_hash = resolved.effective_profile_hash.clone();
    let policy_hash = rightkit_fs::digest::sha256_bytes(policy.as_bytes());
    let tool_schema_hash =
        gateway_tool_schema_hash().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let protocol_version = discovery
        .protocol_version
        .clone()
        .unwrap_or_else(|| adapter.transport_kind().label().to_string());
    let storage = state
        .storage
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let created_at = unix_key(0);
    let binding = rightkit_agent_engine_storage::DriverBindingRow {
        id: binding_id.clone(),
        driver_kind: provider_id.as_str().to_string(),
        session_id: session_id.clone(),
        vendor_session_id: None,
        vendor_thread_id: None,
        vendor_turn_id: None,
        binary_version: discovery.binary_version.clone().unwrap_or_default(),
        schema_hash: tool_schema_hash.clone(),
        status: "qualifying".to_string(),
        last_event_key: None,
        last_event_cursor: None,
        host_agent_id: Some(agent_id.clone()),
        parent_agent_id: String::new(),
        provider_id: Some(provider_id.as_str().to_string()),
        transport_kind: Some(adapter.transport_kind().label().to_string()),
        account_profile_id: Some(profile.id.as_str().to_string()),
        auth_mode: Some(profile.auth_mode.label().to_string()),
        account_fingerprint: profile.account_fingerprint.clone(),
        model_id: None,
        executable_path: Some(executable.to_string_lossy().into_owned()),
        executable_sha256: discovery.executable_sha256.clone(),
        protocol_version: Some(protocol_version.clone()),
        profile_hash: Some(profile_hash.clone()),
        policy_hash: Some(policy_hash.clone()),
        tool_schema_hash: Some(tool_schema_hash.clone()),
        harness_attestation_id: None,
        isolation_mode: Some(adapter.capabilities().isolation_mode.label().to_string()),
        resume_strategy: None,
        context_epoch: 0,
        process_generation: 1,
        created_at: created_at.clone(),
        updated_at: created_at.clone(),
    };
    let lease = rightkit_agent_engine_storage::SessionCapabilityLeaseRow {
        id: lease_id,
        binding_id: binding_id.clone(),
        token_hash: token_hash(&capability_token),
        nonce,
        session_id: session_id.clone(),
        canonical_workspace: workspace.to_string_lossy().into_owned(),
        tool_ceiling_json: serde_json::to_string(&effective_ceiling(
            &live,
            &HARNESS_CHECK_TOOLS
                .iter()
                .map(|name| (*name).to_string())
                .collect::<Vec<_>>(),
        )?)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
        created_at: created_at.clone(),
        expires_at: unix_key(MAX_LEASE_TTL_SECONDS),
        revoked_at: None,
        process_instance_hash: Some(token_hash(&process_instance_secret)),
    };
    {
        let store = storage.lock().await;
        store
            .upsert_driver_binding(&binding)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        store
            .upsert_session_capability_lease(&lease)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    state
        .qualification_bindings
        .write()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .insert(binding_id.clone());
    let observer = DaemonQualificationObserver {
        storage: storage.clone(),
        baselines: tokio::sync::Mutex::new(HashMap::new()),
    };
    let config = rightkit_agents::driver_host::cli_runtime::QualificationConfig {
        probes: adapter.qualification_suite().to_vec(),
        ..rightkit_agents::driver_host::cli_runtime::QualificationConfig::default()
    };
    let inputs = rightkit_agents::driver_host::cli_runtime::QualificationInputs {
        provider_id: provider_id.clone(),
        executable,
        protocol_version,
        profile_hash,
        policy_hash,
        tool_schema_hash,
        operating_system: std::env::consts::OS.to_string(),
        architecture: std::env::consts::ARCH.to_string(),
        isolation_mode: adapter.capabilities().isolation_mode,
        context: rightkit_agents::driver_host::cli_runtime::QualificationContext {
            binding_id: binding_id.clone(),
            agent_id,
            profile,
            mcp_server,
            policy,
            isolated_workspace: workspace.clone(),
            session_id: session_id.clone(),
            model_id: None,
        },
    };
    // The check reads the program's output with blocking calls. Run it on a blocking thread:
    // on a server worker it stopped the engine from answering any request while it waited, and
    // the program's own tool server (which calls back into this engine) could never get through,
    // so every check that needs a tool call ran out its time.
    let registry = state.cli_registry.clone();
    let runtime = tokio::runtime::Handle::current();
    let probes = config.probes.clone();
    let run = tokio::task::spawn_blocking(move || {
        runtime.block_on(
            rightkit_agents::driver_host::cli_runtime::run_qualification(
                &registry, &inputs, &config, &observer,
            ),
        )
    })
    .await
    .unwrap_or_else(|error| Err(std::io::Error::other(error.to_string())));
    if let Ok(mut bindings) = state.qualification_bindings.write() {
        bindings.remove(&binding_id);
    }
    lock_recover(&state.sessions, "sessions").remove(&session_id);
    {
        let store = storage.lock().await;
        let _ = store.revoke_session_capability_lease(&lease.id, &unix_key(0));
        let _ = store.delete_driver_binding(&binding_id);
        let _ = store.delete_session(&session_id);
    }
    let _ = tokio::fs::remove_dir_all(&workspace).await;
    let outcome = run.map_err(|error| {
        tracing::warn!(provider = %provider_id, %error, "CLI qualification failed");
        StatusCode::BAD_GATEWAY
    })?;
    let failed_mandatory = outcome.mandatory_failures(&probes);
    let evidence_json = json!({
        "probes": outcome.results.iter().map(|result| json!({
            "probeId": result.probe_id,
            "polarity": result.polarity,
            "passed": result.passed,
            "detail": result.detail,
        })).collect::<Vec<_>>()
    });
    let attestation = outcome.into_attestation(std::env::consts::OS, std::env::consts::ARCH);
    let row = rightkit_agent_engine_storage::CliHarnessAttestationRow {
        id: attestation.id.clone(),
        provider_id: attestation.provider_id.as_str().to_string(),
        executable_sha256: attestation.executable_sha256.clone(),
        binary_version: attestation.binary_version.clone(),
        protocol_version: attestation.protocol_version.clone(),
        profile_hash: attestation.profile_hash.clone(),
        policy_hash: attestation.policy_hash.clone(),
        tool_schema_hash: attestation.tool_schema_hash.clone(),
        operating_system: attestation.operating_system.clone(),
        architecture: attestation.architecture.clone(),
        isolation_mode: attestation.isolation_mode.label().to_string(),
        result: if failed_mandatory.is_empty() {
            "passed"
        } else {
            "failed"
        }
        .to_string(),
        evidence_json: serde_json::to_string(&evidence_json)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
        verified_at: attestation.verified_at.clone(),
    };
    storage
        .lock()
        .await
        .upsert_cli_harness_attestation(&row)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({
        "providerId": provider_id.as_str(),
        "attestationId": attestation.id,
        "passed": failed_mandatory.is_empty(),
        "failedMandatoryProbes": failed_mandatory,
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IssueLeaseRequest {
    driver_kind: String,
    /// Stable logical agent identity. Legacy callers omit it; their root
    /// session id remains the compatibility identity.
    agent_id: Option<String>,
    binary_version: String,
    schema_hash: String,
    #[serde(default)]
    tools: Vec<String>,
    ttl_seconds: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CapabilityCallRequest {
    call_id: Value,
    name: String,
    #[serde(default = "empty_object")]
    arguments: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StartDriverRequest {
    #[serde(default)]
    binding_id: String,
    executable: Option<String>,
    /// A prior process died after claiming durable work. Resuming requires an
    /// explicit acknowledgement that those effects must not be retried.
    #[serde(default)]
    recover_claimed: bool,
    /// Caller-selected model id, e.g. `"o3"` (Codex) or `"sonnet"` (Claude). Validated by
    /// `CodexLaunchOptions`/`ClaudeLaunchOptions::launch_spec` before it reaches an argv.
    model: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OpenAgentRuntimeRequest {
    runtime: OpenAgentRuntimeSelection,
    role: String,
    parent_agent_id: Option<String>,
    worktree_id: Option<String>,
    #[serde(default)]
    tool_ceiling: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OpenAgentRuntimeSelection {
    kind: String,
    provider_id: String,
    model_id: Option<String>,
    account_profile_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DriverPromptRequest {
    #[serde(default)]
    binding_id: String,
    #[serde(default)]
    vendor_session_id: String,
    text: String,
    request_label: Option<String>,
    /// Images and PDF documents, on a Claude Code turn only.
    #[serde(default)]
    attachments: Vec<crate::api::Attachment>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DriverInterruptRequest {
    #[serde(default)]
    binding_id: String,
    #[serde(default)]
    vendor_session_id: String,
    vendor_turn_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DriverBindingRequest {
    #[serde(default)]
    binding_id: String,
    vendor_session_id: Option<String>,
}

fn empty_object() -> Value {
    json!({})
}

fn canonical_workspace(workspace: &str) -> Result<PathBuf, StatusCode> {
    if crate::api_stores::is_unknown_network_root(workspace) {
        return Err(StatusCode::BAD_REQUEST);
    }
    std::fs::canonicalize(workspace).map_err(|_| StatusCode::BAD_REQUEST)
}

fn token_hash(token: &str) -> String {
    rightkit_crypto::hex_encode(&rightkit_crypto::sha256(token.as_bytes()))
}

pub(crate) fn unix_key(offset_seconds: u64) -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs()
        .saturating_add(offset_seconds);
    format!("{seconds:020}")
}

fn tool_result_json(result: ToolResult) -> Value {
    json!({
        "content": [{"type": "text", "text": result.content}],
        "isError": result.is_error,
        "_meta": {
            "mutationCount": result.mutations.len(),
            "processId": result.process_id,
            "mediaType": result.media_type,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn provider_probe_that_never_completes_yields_timed_out_entry_within_cap() {
        let cap = std::time::Duration::from_millis(100);
        let started = std::time::Instant::now();
        let entries = probe_providers_with_cap(
            vec!["fast".to_string(), "hung".to_string(), "absent".to_string()],
            cap,
            |id| async move {
                match id.as_str() {
                    "fast" => Some(json!({"providerId": "fast", "installed": true})),
                    "hung" => std::future::pending::<Option<Value>>().await,
                    _ => None,
                }
            },
            |id| Some(json!({"providerId": id, "unavailable": true, "timedOut": true})),
        )
        .await;
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(entries.len(), 2, "absent provider is skipped: {entries:?}");
        assert_eq!(entries[0]["installed"], true);
        assert_eq!(entries[1]["providerId"], "hung");
        assert_eq!(entries[1]["timedOut"], true);
    }

    #[tokio::test]
    async fn can_use_tool_request_routes_through_approval_and_denies_without_a_live_session() {
        let state = crate::scratch_state::scratch_daemon();
        let params = json!({
            "tool_name": "mcp__host__write_file",
            "input": {"path": "a.txt"},
            "tool_use_id": "toolu_1",
        });
        // The approval function is what the event consumer calls; with no live session (the
        // same outcome as a stop or timeout) it must deny, never allow.
        let answer = crate::api_sessions::approvals::answer_claude_can_use_tool(
            &state,
            "missing-session",
            &params,
        )
        .await;
        assert_eq!(answer["behavior"], "deny");
        // The wrapper then hands that answer to the driver host; with no running process the
        // write is refused and logged, and the call returns instead of hanging.
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            super::driver_lifecycle::answer_can_use_tool_request(
                &state,
                "no-binding",
                "missing-session",
                json!("req-1"),
                &params,
            ),
        )
        .await
        .expect("can_use_tool wrapper must not hang");
    }

    fn route_binding(
        profile_hash: &str,
        model_id: Option<&str>,
    ) -> rightkit_agent_engine_storage::DriverBindingRow {
        rightkit_agent_engine_storage::DriverBindingRow {
            id: "binding-route".into(),
            driver_kind: "codex".into(),
            session_id: "session".into(),
            vendor_session_id: None,
            vendor_thread_id: None,
            vendor_turn_id: None,
            binary_version: "1".into(),
            schema_hash: "schema".into(),
            status: "connected".into(),
            last_event_key: None,
            last_event_cursor: None,
            host_agent_id: Some("agent".into()),
            parent_agent_id: String::new(),
            provider_id: Some("codex".into()),
            transport_kind: Some("app_server".into()),
            account_profile_id: Some("codex/default".into()),
            auth_mode: Some("native_cli_account".into()),
            account_fingerprint: None,
            model_id: model_id.map(str::to_string),
            executable_path: None,
            executable_sha256: None,
            protocol_version: None,
            profile_hash: Some(profile_hash.into()),
            policy_hash: None,
            tool_schema_hash: None,
            harness_attestation_id: None,
            isolation_mode: None,
            resume_strategy: None,
            context_epoch: 0,
            process_generation: 1,
            created_at: "0".into(),
            updated_at: "0".into(),
        }
    }

    fn resolved_route(profile_hash: &str, model_id: Option<&str>) -> ResolvedCliLaunchRoute {
        ResolvedCliLaunchRoute {
            launch_profile: default_cli_profile(
                rightkit_agents::driver_host::cli_runtime::CliProviderId::new("codex"),
            ),
            effective_profile_hash: profile_hash.into(),
            model_id: model_id.map(str::to_string),
        }
    }

    #[test]
    fn root_open_native_requires_profile_metadata() {
        let provider = rightkit_agents::driver_host::cli_runtime::CliProviderId::new("codex");
        assert!(missing_default_profile_is_allowed(
            CliRouteMode::Native,
            &provider,
            "codex/default",
        ));
    }

    #[test]
    fn native_missing_profile_is_rejected() {
        let provider = rightkit_agents::driver_host::cli_runtime::CliProviderId::new("claude");
        assert!(!missing_default_profile_is_allowed(
            CliRouteMode::Native,
            &provider,
            "claude/default",
        ));
        assert!(matches!(
            parse_cli_route_mode("native"),
            Ok(CliRouteMode::Native)
        ));
    }

    #[test]
    fn recovery_refuses_route_or_model_tuple_drift_before_lease_rotation() {
        let binding = route_binding("effective-a", Some("model-a"));
        assert!(binding_route_tuple_matches(
            &binding,
            &resolved_route("effective-a", Some("model-a")),
        ));
        assert!(!binding_route_tuple_matches(
            &binding,
            &resolved_route("effective-b", Some("model-a")),
        ));
        assert!(!binding_route_tuple_matches(
            &binding,
            &resolved_route("effective-a", Some("model-b")),
        ));
    }

    #[test]
    fn schema_drift_is_detected_for_protocol_derived_kinds() {
        let current = protocol_schema_hash("claude", "2.1.220");
        assert_eq!(
            binding_schema_drifted("claude", "2.1.220", &current),
            Some(false),
            "a binding recorded under this build must not read as drifted"
        );
        assert_eq!(
            binding_schema_drifted("claude", "2.1.220", "sha256:from-an-older-protocol"),
            Some(true),
            "a binding recorded under a protocol this build no longer emits must be flagged"
        );
    }

    #[test]
    fn token_hash_is_stable_and_does_not_contain_plaintext() {
        let token = "lease.nonce.secretsecretsecretsecretsecretsecretsecretsecretsecretsecret";
        let hash = token_hash(token);
        assert_eq!(hash.len(), 64);
        assert!(!hash.contains("secret"));
        assert_eq!(hash, token_hash(token));
    }

    #[test]
    fn driver_mcp_credentials_exclude_daemon_master_token() {
        let secrets = driver_mcp_secret_environment();
        assert!(!secrets.contains(&rightkit_agent_config::env_name("DAEMON_TOKEN")));
        assert_eq!(
            secrets,
            [
                rightkit_agent_config::env_name("GATEWAY_TOKEN"),
                rightkit_agent_config::env_name("DRIVER_INSTANCE_SECRET"),
            ]
        );
    }

    #[test]
    fn flat_delegate_hints_build_authenticated_cli_runtime() {
        let options = build_delegate_spawn_options(
            &json!({
                "role": "researcher",
                "task": "compare providers",
                "providerHint": "codex",
                "modelHint": "gpt-5"
            }),
            "delegate_task",
        )
        .unwrap();
        assert_eq!(
            options.runtime,
            Some(SpawnRuntimeKind::AuthenticatedCli {
                provider_id: "codex".into(),
                model_id: Some("gpt-5".into()),
                account_profile_id: "codex/default".into(),
            })
        );
    }

    #[test]
    fn delegation_schemas_advertise_flat_provider_and_model_hints() {
        let registry = ToolRegistry::build_default();
        for name in ["delegate_task", "delegate_parallel"] {
            let schema = capability_schema(&registry, name).unwrap();
            let item = if name == "delegate_task" {
                &schema["inputSchema"]
            } else {
                &schema["inputSchema"]["properties"]["tasks"]["items"]
            };
            assert_eq!(item["properties"]["providerHint"]["type"], "string");
            assert_eq!(item["properties"]["modelHint"]["type"], "string");
        }
    }

    #[test]
    fn unix_keys_preserve_expiry_order() {
        assert!(unix_key(60) > unix_key(0));
    }

    #[test]
    fn driver_contract_schemas_expose_lifecycle_auth_and_discovery() {
        let discovery = driver_discovery_response_schema();
        assert_eq!(
            discovery["properties"]["driverKind"]["enum"],
            json!(["claude"])
        );
        assert_eq!(
            discovery["properties"]["capabilities"]["properties"]["requiresLease"]["const"],
            true
        );
        let status = driver_status_response_schema();
        assert_eq!(
            status["required"],
            json!([
                "sessionId",
                "driverKind",
                "authRequired",
                "lifecycle",
                "drivers"
            ])
        );
        assert_eq!(
            status["properties"]["lifecycle"]["enum"],
            json!(["native", "ready", "authentication_required", "not_resumed"])
        );
        assert_eq!(driver_lifecycle("unknown"), "failed");
        assert_eq!(driver_lifecycle("recovery_required"), "recovery_required");
        assert!(driver_diagnostic("recovery_required").is_some());
    }

    /// Builds a `DaemonState` backed by an in-memory storage instance
    /// containing the given session rows, none of which are resumed into the
    /// in-memory session map. Mirrors `LiveSession` restored from Recents:
    /// present in storage, absent from `state.sessions`.
    fn state_with_storage_only_sessions(
        rows: &[rightkit_agent_engine_storage::SessionRow],
    ) -> DaemonState {
        crate::scratch_state::use_scratch_state();
        let store = rightkit_agent_engine_storage::Storage::open_in_memory().unwrap();
        for row in rows {
            store.create_session(row).unwrap();
        }
        let storage: crate::api::SharedStorage =
            std::sync::Arc::new(tokio::sync::Mutex::new(store)).into();
        DaemonState::new("").with_storage(storage)
    }

    fn dormant_session_row(
        id: &str,
        driver_kind_json: &str,
    ) -> rightkit_agent_engine_storage::SessionRow {
        rightkit_agent_engine_storage::SessionRow {
            id: id.to_string(),
            title: "Restored from Recents".to_string(),
            workspace_root: "/tmp/dormant-workspace".to_string(),
            created_at: "2026-08-01T00:00:00Z".to_string(),
            updated_at: "2026-08-01T00:00:00Z".to_string(),
            parent_session_id: None,
            role: None,
            status: "dormant".to_string(),
            config_json: json!({ "driverKind": driver_kind_json }).to_string(),
            tags: String::new(),
            recovery_marker: None,
        }
    }

    #[tokio::test]
    async fn driver_status_reports_calm_state_for_storage_only_session_instead_of_404() {
        let state =
            state_with_storage_only_sessions(&[dormant_session_row("dormant-session", "codex")]);

        let response = driver_status(State(state), Path("dormant-session".to_string()))
            .await
            .expect("a session that exists in storage must not 404 from a status poll");
        let body = response.0;

        assert_eq!(body["sessionId"], json!("dormant-session"));
        assert_eq!(body["driverKind"], json!("codex"));
        assert_eq!(body["authRequired"], json!(false));
        assert_eq!(body["lifecycle"], json!("not_resumed"));
        assert_eq!(body["drivers"], json!([]));
    }

    #[tokio::test]
    async fn driver_status_404s_only_when_unknown_to_memory_and_storage() {
        let state = state_with_storage_only_sessions(&[]);

        let error = driver_status(State(state), Path("never-existed".to_string()))
            .await
            .expect_err("a session absent from both memory and storage is genuinely missing");

        assert_eq!(error, StatusCode::NOT_FOUND);
    }

    #[test]
    fn gateway_annotations_mark_only_memory_recall_read_only() {
        let registry = ToolRegistry::build_default();
        let memory = capability_schema(&registry, "memory_recall").unwrap();
        let verify = capability_schema(&registry, "verify").unwrap();
        let read_file = capability_schema(&registry, "read_file").unwrap();

        assert_eq!(memory["annotations"]["readOnlyHint"], json!(true));
        assert_eq!(memory["annotations"]["idempotentHint"], json!(true));
        for tool in [&verify, &read_file] {
            assert_eq!(tool["annotations"]["readOnlyHint"], json!(false));
            assert_eq!(tool["annotations"]["destructiveHint"], json!(false));
            assert_eq!(tool["annotations"]["idempotentHint"], json!(false));
            assert_eq!(tool["annotations"]["openWorldHint"], json!(false));
        }
    }

    #[test]
    fn safe_driver_ceiling_never_auto_adds_execution_specials() {
        let tools = effective_ceiling_for(true, &[], &[], &[]).unwrap();

        assert!(tools.iter().any(|tool| tool == "read_file"));
        assert!(tools.iter().any(|tool| tool == "memory_recall"));
        for forbidden in ["delegate_task", "delegate_parallel", "verify"] {
            assert!(!tools.iter().any(|tool| tool == forbidden));
        }
    }

    #[test]
    fn safe_driver_ceiling_intersects_allowed_tools_but_keeps_memory_recall() {
        let allowed = vec!["read_file".to_string()];
        let tools = effective_ceiling_for(true, &allowed, &[], &[]).unwrap();

        assert_eq!(tools, vec!["memory_recall", "read_file"]);
    }

    #[test]
    fn safe_driver_ceiling_honors_memory_recall_denial() {
        let denied = vec!["memory_recall".to_string()];
        let tools = effective_ceiling_for(true, &[], &denied, &[]).unwrap();

        assert!(!tools.iter().any(|tool| tool == "memory_recall"));
        assert!(!tools.iter().any(|tool| tool == "delegate_task"));
    }

    #[test]
    fn normal_driver_ceiling_preserves_special_tool_behavior() {
        let allowed = vec!["read_file".to_string()];
        let tools = effective_ceiling_for(false, &allowed, &[], &[]).unwrap();

        for special in SPECIAL_TOOLS {
            assert!(tools.iter().any(|tool| tool == special));
        }
        assert!(tools.iter().any(|tool| tool == "read_file"));
    }

    #[test]
    fn claude_stays_starting_after_init_until_the_gateway_is_observed() {
        let session_started = NormalizedEventKind::SessionStarted {
            vendor_session_id: "claude-session".into(),
            init: None,
        };
        let assistant_delta = NormalizedEventKind::AssistantDelta {
            text: "working".into(),
        };
        let gateway_tool = NormalizedEventKind::ToolCallStarted {
            call_id: "tool-1".into(),
            tool_name: format!(
                "{}__read_file",
                rightkit_agents::driver_host::host_names::mcp_tool_scope()
            ),
            arguments: json!({}),
        };

        assert_eq!(
            driver_status_after_event(DriverKind::Claude, "starting", &session_started),
            "starting"
        );
        assert_eq!(
            driver_status_after_event(DriverKind::Claude, "starting", &assistant_delta),
            "starting"
        );
        assert_eq!(
            driver_status_after_event(DriverKind::Claude, "starting", &gateway_tool),
            "ready"
        );
    }

    fn limit(status: &str) -> NormalizedEventKind {
        NormalizedEventKind::RateLimit {
            account: None,
            status: status.into(),
            rate_limit_type: Some("five_hour".into()),
            resets_at: Some(1_790_000_000),
            utilization: Some(0.5),
            overage_status: None,
            error_code: None,
            details: None,
        }
    }

    #[test]
    fn driver_rate_limit_state_recovers_after_a_failed_probe() {
        use super::driver_lifecycle::{
            driver_rate_limit_state, observe_driver_rate_limit,
            record_driver_rate_limit_probe_failure,
        };
        use rightkit_agents::driver_host::RateLimitState;
        let id = "rl-test-recover";
        assert_eq!(
            driver_rate_limit_state(id, "claude"),
            RateLimitState::NoData
        );
        assert!(!observe_driver_rate_limit(
            id,
            &NormalizedEventKind::TurnCompleted
        ));
        assert_eq!(
            driver_rate_limit_state(id, "claude"),
            RateLimitState::NoData
        );

        record_driver_rate_limit_probe_failure(id, "driver exited with code Some(1)");
        assert!(matches!(
            driver_rate_limit_state(id, "claude"),
            RateLimitState::ProbeFailed {
                last_known: None,
                ..
            }
        ));

        assert!(observe_driver_rate_limit(id, &limit("allowed")));
        assert!(matches!(
            driver_rate_limit_state(id, "claude"),
            RateLimitState::Known { .. }
        ));

        // A later failure keeps the last snapshot so the UI can show it as stale ...
        record_driver_rate_limit_probe_failure(id, "protocol error");
        match driver_rate_limit_state(id, "claude") {
            RateLimitState::ProbeFailed {
                last_known: Some(last),
                ..
            } => {
                assert_eq!(last.status, "allowed")
            }
            other => panic!("expected ProbeFailed with a snapshot, got {other:?}"),
        }
        // ... and the next event recovers it.
        assert!(observe_driver_rate_limit(id, &limit("rejected")));
        match driver_rate_limit_state(id, "claude") {
            RateLimitState::Known { snapshot } => assert_eq!(snapshot.status, "rejected"),
            other => panic!("expected Known, got {other:?}"),
        }
    }

    #[test]
    fn providers_without_usage_reporting_are_unsupported_not_no_data() {
        use super::driver_lifecycle::{
            driver_rate_limit_state, record_driver_rate_limit_probe_failure,
        };
        use rightkit_agents::driver_host::RateLimitState;
        let id = "rl-test-agy";
        assert!(matches!(
            driver_rate_limit_state(id, "antigravity"),
            RateLimitState::Unsupported { .. }
        ));
        // rightkit-agents: a probe failure replaces the stored Unsupported with ProbeFailed, but the
        // status view re-marks kinds that never report usage, so it still reads Unsupported.
        record_driver_rate_limit_probe_failure(id, "boom");
        assert!(matches!(
            driver_rate_limit_state(id, "antigravity"),
            RateLimitState::Unsupported { .. }
        ));
        let json = serde_json::to_value(driver_rate_limit_state(id, "antigravity")).unwrap();
        assert_eq!(json["state"], "unsupported");
        assert_eq!(
            serde_json::to_value(driver_rate_limit_state("rl-test-claude", "claude")).unwrap()
                ["state"],
            "noData"
        );
    }

    #[test]
    fn rate_limit_telemetry_keeps_status_and_projects_account_event() {
        let who =
            rightkit_agents::driver_host::ClaudeAccountIdentity::api_key("claude", "team", "Team");
        let capped = NormalizedEventKind::RateLimit {
            account: Some(who.clone()),
            status: "rejected".into(),
            rate_limit_type: Some("five_hour".into()),
            resets_at: Some(1_790_000_000),
            utilization: Some(1.0),
            overage_status: None,
            error_code: None,
            details: None,
        };
        assert_eq!(
            driver_status_after_event(DriverKind::Claude, "ready", &capped),
            "ready"
        );
        assert_eq!(
            driver_status_after_event(DriverKind::Claude, "starting", &capped),
            "starting"
        );
        match super::driver_lifecycle::account_protocol_event("s", 7, "t", &capped) {
            Some(rightkit_agent_engine_protocol::ProtocolEvent::AccountRateLimited {
                account,
                account_id,
                account_kind,
                email,
                status,
                resets_at,
                ..
            }) => {
                assert_eq!(account, "Team");
                assert_eq!(account_id.as_deref(), Some("api_key/claude/team"));
                assert_eq!(account_kind.as_deref(), Some("api_key"));
                assert_eq!(email, None);
                assert_eq!(status, "rejected");
                assert_eq!(resets_at, Some(1_790_000_000));
            }
            other => panic!("unexpected {other:?}"),
        }
        let cost = NormalizedEventKind::TurnCostReported {
            account: Some(who),
            total_cost_usd: Some(0.5),
            duration_ms: None,
            num_turns: Some(1),
            model_usage: vec![],
        };
        assert!(matches!(
            super::driver_lifecycle::account_protocol_event("s", 8, "t", &cost),
            Some(rightkit_agent_engine_protocol::ProtocolEvent::AccountUsageReported { .. })
        ));
        assert!(super::driver_lifecycle::account_protocol_event(
            "s",
            9,
            "t",
            &NormalizedEventKind::TurnCompleted
        )
        .is_none());
    }

    #[tokio::test]
    async fn list_driver_models_returns_a_static_empty_catalogue_for_claude() {
        let response = list_driver_models(Path("claude".to_string()))
            .await
            .expect("claude must not require a live process query");
        let body = response.0;
        assert_eq!(body["models"], json!([]));
        assert_eq!(body["source"], json!("static"));
    }

    #[tokio::test]
    async fn list_driver_models_rejects_an_unknown_driver_kind() {
        let error = list_driver_models(Path("bogus".to_string()))
            .await
            .expect_err("an unrecognized driver kind must fail closed");
        assert_eq!(error.0, StatusCode::BAD_REQUEST);
        assert_eq!(
            error.1 .0["error"],
            json!("unknown driver kind: bogus"),
            "the caller has to be told which kind was rejected"
        );
    }

    #[test]
    fn driver_models_response_schema_documents_the_source_marker_and_model_fields() {
        let schema = driver_models_response_schema();
        assert_eq!(
            schema["properties"]["source"]["enum"],
            json!(["codex-app-server", "static"])
        );
        assert_eq!(
            schema["properties"]["models"]["items"]["required"],
            json!(["id", "isDefault"])
        );
    }

    #[tokio::test]
    async fn can_use_tool_with_no_human_client_is_denied_at_once_as_unattended() {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().to_string_lossy().into_owned();
        let state = crate::scratch_state::scratch_daemon().with_engine(crate::api::EngineConfig {
            api_key: "test-key".into(),
            model_id: "test-model".into(),
            base_url: "http://127.0.0.1:9/v1".into(),
            fallback_models: vec![],
        });
        // An untrusted workspace would be refused for that reason instead.
        let trust = crate::api_stores::upsert_workspace_trust_record(
            &root.path().join("trust.json"),
            crate::api_session_config_dtos_tools::workspace_trust_key(&workspace),
            crate::api_stores::WorkspaceTrustRecord {
                trust: "trusted".into(),
                approved_by: None,
                updated_at: "2026-01-01T00:00:00Z".into(),
            },
        )
        .unwrap();
        *state.workspace_trust_store.lock().unwrap() = trust;
        state.create_session_with_options(
            "can-use-tool",
            None,
            &workspace,
            "can_use_tool",
            None,
            crate::api::SessionRuntimeOptions {
                permission_mode: Some(rightkit_agent_policy::PermissionMode::Ask),
                ..crate::api::SessionRuntimeOptions::default()
            },
        );
        let params = json!({
            "tool_name": format!("mcp__{}__write_file", crate::host_identity::app()),
            "input": {"path": root.path().join("a.txt"), "content": "x"},
            "tool_use_id": "toolu_unattended",
        });
        let answer = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            crate::api_sessions::approvals::answer_claude_can_use_tool(
                &state,
                "can-use-tool",
                "toolu_unattended",
                &params,
            ),
        )
        .await
        .expect("an unattended can_use_tool request is denied at once, not after a wait");
        assert_eq!(answer["behavior"], "deny", "{answer}");
        assert!(
            answer["message"]
                .as_str()
                .unwrap_or_default()
                .contains("unattended"),
            "{answer}"
        );
    }
}

#[cfg(test)]
mod driver_lease_refusal_tests {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    use crate::api::{build_router, DaemonState};

    /// A driver start without a valid capability lease fails closed, and an
    /// unknown session answers the same way as a bad lease.
    #[tokio::test]
    async fn driver_start_without_a_valid_lease_is_unauthorized() {
        crate::scratch_state::use_scratch_state();
        let state = DaemonState::new("");
        let workspace = tempfile::tempdir().unwrap();
        state.create_session(
            "s-lease",
            None,
            &workspace.path().to_string_lossy(),
            "Lease",
            None,
        );
        let app = build_router(state);
        for session in ["s-lease", "s-unknown"] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!("/sessions/{session}/driver/start"))
                        .header("content-type", "application/json")
                        .body(Body::from(r#"{"bindingId":"unauthorized-binding"}"#))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{session}");
        }
    }
}
