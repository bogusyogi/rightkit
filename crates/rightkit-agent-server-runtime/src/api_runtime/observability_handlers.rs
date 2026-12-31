use super::*;

/// Export captured high-quality run trajectories as OpenAI chat fine-tuning
/// JSONL (one record per line). `?min_gds=` filters by quality (default 0.90).
pub(super) async fn export_finetuning(
    State(state): State<RuntimeCtx>,
    headers: HeaderMap,
    Query(q): Query<FinetuneExportQuery>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if let Err(status) = enforce_trusted_source_authority(&headers) {
        return status.into_response();
    }
    let min_gds = q.min_gds.unwrap_or(0.90);
    match state.trajectories.export_jsonl(min_gds) {
        Ok(body) => (
            [(axum::http::header::CONTENT_TYPE, "application/x-ndjson")],
            body,
        )
            .into_response(),
        Err(error) => {
            tracing::warn!(%error, "fine-tuning export failed");
            axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

pub(super) async fn get_audit(
    State(state): State<RuntimeCtx>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, StatusCode> {
    enforce_trusted_source_authority(&headers)?;
    let entries = state.audit.entries();
    let verified = crate::audit::AuditLog::verify(&entries);
    Ok(Json(serde_json::json!({
        "verified": verified,
        "entries": entries,
    })))
}

pub(super) async fn get_runtime_middleware(
    State(state): State<RuntimeCtx>,
) -> Json<serde_json::Value> {
    crate::api_plugins::sync_plugin_middleware(&state.plugin_dir, &state.runtime_middleware);
    let registry = lock_recover(&state.runtime_middleware, "state.runtime_middleware");
    Json(serde_json::to_value(registry.snapshot()).unwrap_or(serde_json::Value::Null))
}

pub(super) async fn set_runtime_middleware_enabled(
    State(state): State<RuntimeCtx>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<SetMiddlewareEnabledBody>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    enforce_trusted_source_authority(&headers)?;
    require_license_feature(&state, "evolution")?;
    let mut registry = lock_recover(&state.runtime_middleware, "state.runtime_middleware");
    let Some(middleware) = registry.set_enabled(&id, body.enabled) else {
        return Err(StatusCode::NOT_FOUND);
    };
    Ok(Json(serde_json::json!({
        "updated": true,
        "middleware": middleware,
    })))
}

pub(super) async fn get_runtime_spans(
    State(state): State<RuntimeCtx>,
    Query(q): Query<RuntimeSessionQuery>,
) -> Json<serde_json::Value> {
    let registry = lock_recover(&state.runtime_middleware, "state.runtime_middleware");
    Json(serde_json::json!({
        "spans": registry.spans(q.session_id.as_deref()),
    }))
}

pub(super) async fn get_runtime_span(
    State(state): State<RuntimeCtx>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let registry = lock_recover(&state.runtime_middleware, "state.runtime_middleware");
    let Some(span) = registry.span(&id) else {
        return Err(StatusCode::NOT_FOUND);
    };
    Ok(Json(
        serde_json::to_value(span).unwrap_or(serde_json::Value::Null),
    ))
}

pub(super) async fn get_runtime_observations(
    State(state): State<RuntimeCtx>,
    Query(q): Query<RuntimeSessionQuery>,
) -> Json<serde_json::Value> {
    let registry = lock_recover(&state.runtime_middleware, "state.runtime_middleware");
    Json(serde_json::json!({
        "observations": registry.observations(q.session_id.as_deref()),
    }))
}

/// Run the CoEvoSkills synthesis loop with real LLM callbacks.
///
/// Takes a task description and optional template, runs synthesize -> jury-verify
/// -> refine cycles (up to 4), and returns the resulting `SkillBundle` as JSON.
/// Returns 503 if no provider is configured.
pub(super) async fn synthesize_skill_handler(
    State(state): State<RuntimeCtx>,
    headers: HeaderMap,
    Json(body): Json<SynthesizeSkillBody>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    enforce_trusted_source_authority(&headers)?;
    use rightkit_agent_learning::types::{Proposal, ProposalKind, ProposalStatus};

    let cfg = state
        .engine_cfg
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let loop_ = crate::skill_loop::build_skill_synthesis_loop(cfg);

    let proposal = Proposal {
        id: format!("synth-{}", now_millis()),
        kind: ProposalKind::Skill,
        summary: body.task_description.clone(),
        evidence: if body.template.is_empty() {
            "from synthesis endpoint".to_string()
        } else {
            format!("template: {}", body.template)
        },
        score: 0.0,
        status: ProposalStatus::Candidate,
        created_at: now_iso(),
        age_sessions: 0,
        rejection_reason: None,
    };

    let bundle = loop_.synthesize(&[&proposal]).await;
    Ok(Json(
        serde_json::to_value(&bundle).unwrap_or(serde_json::Value::Null),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AdmissionTraceQuery {
    pub(super) call_id: String,
}

pub(super) async fn get_admission_trace(
    Query(q): Query<AdmissionTraceQuery>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let stages = rightkit_agent_engine_core::admission_trace::stages(&q.call_id);
    if stages.is_empty() {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(Json(serde_json::json!({
        "schema": crate::host_identity::schema("admission-trace.v1"),
        "callId": q.call_id,
        "stages": stages,
        "reachedExecute": rightkit_agent_engine_core::admission_trace::reached_execute(&q.call_id),
        "canonicalOrder": rightkit_agent_engine_core::admission_trace::canonically_ordered(&q.call_id),
    })))
}
