use super::*;

pub(super) fn route_with_context_ingest_lease(
    store: &MemoryStore,
    catalog: Option<&ContextCatalog>,
    context_ingest_lease: Option<&crate::context_telemetry::ContextIngestLease>,
    method: &str,
    url: &str,
    body: &str,
    push_control: Option<&PushRequestControl>,
) -> (u16, String) {
    let path = route_path(url);
    if body.len() > MAX_BODY_BYTES {
        if record_http_rejection(store, path, "failed", "request_too_large").is_err() {
            return (
                500,
                serde_json::json!({ "error": "external lifecycle accounting unavailable" })
                    .to_string(),
            );
        }
        return (413, "{\"error\":\"request body too large\"}".to_string());
    }
    if method == "POST" && path == crate::adapt_service::OPERATOR_PATH {
        return crate::adapt_service::operator_response(store, body);
    }
    if method == "POST" && path == crate::adapt_service::OBSERVATION_PATH {
        return observation_response_and_publish(store, catalog, body);
    }
    if method == "GET" && path == "/metrics" {
        return (200, store.metrics_json().to_string());
    }
    if method == "GET" && path == "/activity" {
        return (200, store.activity_json(20).to_string());
    }
    if method == "GET" && path == "/graph" {
        return (
            200,
            store.relationship_graph_json(3, 0.55, false).to_string(),
        );
    }
    if method == "GET" && path == "/analysis" {
        return analysis_response(&configured_analysis_directory());
    }
    if method == "POST" && path == "/anchor/retrieve" {
        return anchor_retrieve_response(body);
    }
    if method == "POST" && path == "/memory-lifecycle" {
        let Some(_lease) = context_ingest_lease else {
            return (503, r#"{"error":"verified startup lease required"}"#.into());
        };
        let value = match json_body(body) {
            Ok(value) => value,
            Err(response) => return response,
        };
        let request: MemoryLifecycleOperationV1 =
            match serde_json::from_value(value.clone()) {
                Ok(request) => request,
                Err(error) => return (
                    400,
                    serde_json::json!({"error": format!("invalid lifecycle operation: {error}")})
                        .to_string(),
                ),
            };
        let request_digest = sha256_bytes(body.as_bytes());
        let actor = match VerifiedMemoryActor::from_execution_context(
            "membrane-runtime",
            "A1",
            "startup_lease",
            &format!("lifecycle-{}", &request_digest[..16]),
            &format!("lifecycle-{}", &request_digest[16..32]),
        ) {
            Ok(actor) => actor,
            Err(error) => return (403, serde_json::json!({"error": error}).to_string()),
        };
        return match store.execute_lifecycle_operation(&request, &actor) {
            Ok(receipt) => (
                200,
                serde_json::to_string(&receipt)
                    .unwrap_or_else(|_| "{\"error\":\"serialization failed\"}".into()),
            ),
            Err(error) => (409, serde_json::json!({"error": error}).to_string()),
        };
    }
    if method == "POST" && matches!(path, "/expand" | "/push/resolve") {
        return match push_control {
            Some(control) => crate::push::api::http_response_with_control(
                "membrane_push_resolve",
                body,
                control.deadline,
                &control.cancellation,
            ),
            None => crate::push::api::http_response("membrane_push_resolve", body),
        };
    }
    if method == "POST" && path == "/push/prepare" {
        return match push_control {
            Some(control) => crate::push::api::http_response_with_control(
                "membrane_push_prepare",
                body,
                control.deadline,
                &control.cancellation,
            ),
            None => crate::push::api::http_response("membrane_push_prepare", body),
        };
    }
    if method == "POST" && path == "/federate" {
        return match push_control {
            Some(control) => with_inherited_push_control(control.clone(), || {
                federate_route_response(store, body)
            }),
            None => federate_route_response(store, body),
        };
    }
    if method == "POST" && path == "/freshness" {
        let v = match json_body(body) {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        let Some(requested) = v
            .get("repoRoot")
            .and_then(|value| value.as_str())
            .filter(|value| !value.trim().is_empty())
        else {
            return (
                400,
                serde_json::json!({ "error": "repoRoot required" }).to_string(),
            );
        };
        let repo_root = match crate::freshness::canonical_repo_root(
            std::path::Path::new(requested),
            &configured_workspace_root(),
        ) {
            Ok(root) => root,
            Err(error) if error == "repoRoot is outside the configured workspace" => {
                return (403, serde_json::json!({ "error": error }).to_string());
            }
            Err(error) => return (400, serde_json::json!({ "error": error }).to_string()),
        };
        let verdict = crate::freshness::evaluate_repository_freshness(store, repo_root.clone());
        return freshness_response_body(&v, &verdict, &repo_root);
    }
    if method == "POST" && path == "/skills-snapshot" {
        return match store.skills_snapshot() {
            Ok(snapshot) => match serde_json::to_string(&snapshot) {
                Ok(payload) => (200, payload),
                Err(_) => (
                    500,
                    serde_json::json!({ "error": "skills snapshot serialization failed" })
                        .to_string(),
                ),
            },
            Err(_) => (
                500,
                serde_json::json!({ "error": "skills snapshot unavailable" }).to_string(),
            ),
        };
    }
    if method == "POST" && path == "/v1/telemetry/events:batch" {
        let Some(context_ingest_lease) = context_ingest_lease else {
            return (
                503,
                serde_json::json!({ "error": "active telemetry lease unavailable" }).to_string(),
            );
        };
        let batch = match serde_json::from_str::<crate::context_telemetry::ContextEventBatch>(body)
        {
            Ok(batch) => batch,
            Err(_) => {
                return (
                    400,
                    serde_json::json!({ "error": "invalid context telemetry batch" }).to_string(),
                );
            }
        };
        return match store
            .db()
            .ingest_local_context_events(&batch, context_ingest_lease)
        {
            Ok(receipt) => {
                let status = if receipt.inserted == 0 { 200 } else { 201 };
                match serde_json::to_string(&receipt) {
                    Ok(payload) => (status, payload),
                    Err(_) => (
                        500,
                        serde_json::json!({ "error": "telemetry receipt serialization failed" })
                            .to_string(),
                    ),
                }
            }
            Err(crate::context_telemetry::ContextTelemetryError::Invalid(error)) => {
                (400, serde_json::json!({ "error": error }).to_string())
            }
            Err(crate::context_telemetry::ContextTelemetryError::Conflict { event_id }) => (
                409,
                serde_json::json!({
                    "error": "event_id conflicts with an existing canonical event",
                    "event_id": event_id,
                })
                .to_string(),
            ),
            Err(crate::context_telemetry::ContextTelemetryError::AttributionMismatch) => (
                403,
                serde_json::json!({
                    "error": "context telemetry attribution does not match active installation"
                })
                .to_string(),
            ),
            Err(crate::context_telemetry::ContextTelemetryError::Database(_)) => (
                500,
                serde_json::json!({ "error": "context telemetry storage unavailable" }).to_string(),
            ),
        };
    }
    if method == "POST" && path == "/v1/telemetry/observable-events:batch" {
        let Some(context_ingest_lease) = context_ingest_lease else {
            return (
                503,
                serde_json::json!({ "error": "active telemetry lease unavailable" }).to_string(),
            );
        };
        let batch =
            match serde_json::from_str::<crate::context_telemetry::ObservableEventBatchV1>(body) {
                Ok(batch) => batch,
                Err(_) => {
                    return (
                        400,
                        serde_json::json!({ "error": "invalid observable event batch" })
                            .to_string(),
                    );
                }
            };
        return match store
            .db()
            .ingest_observable_events(&batch, context_ingest_lease)
        {
            Ok(receipt) => {
                let status = if receipt.inserted == 0 { 200 } else { 201 };
                match serde_json::to_string(&receipt) {
                    Ok(payload) => (status, payload),
                    Err(_) => (
                        500,
                        serde_json::json!({ "error": "observable receipt serialization failed" })
                            .to_string(),
                    ),
                }
            }
            Err(crate::context_telemetry::ContextTelemetryError::Invalid(error)) => {
                (400, serde_json::json!({ "error": error }).to_string())
            }
            Err(crate::context_telemetry::ContextTelemetryError::Conflict { event_id }) => (
                409,
                serde_json::json!({
                    "error": "event_id conflicts with an existing canonical event",
                    "event_id": event_id,
                })
                .to_string(),
            ),
            Err(crate::context_telemetry::ContextTelemetryError::AttributionMismatch) => (
                403,
                serde_json::json!({
                    "error": "observable event attribution does not match active installation"
                })
                .to_string(),
            ),
            Err(crate::context_telemetry::ContextTelemetryError::Database(_)) => (
                500,
                serde_json::json!({ "error": "observable event storage unavailable" }).to_string(),
            ),
        };
    }
    if method == "POST" && path == "/v1/telemetry/observable-events:query-taste" {
        return observable_query_response(store, body, ObservableQueryRoute::Taste);
    }
    if method == "POST" && path == "/v1/telemetry/observable-events:query-insights" {
        return observable_query_response(store, body, ObservableQueryRoute::Insights);
    }
    if method == "POST" && path == "/v1/telemetry/observable-events:query-forge-time" {
        return observable_query_response(store, body, ObservableQueryRoute::ForgeTimeAccounting);
    }
    if method == "POST" && path == "/v1/memories:batch" {
        let request = match serde_json::from_str::<MemoryBatchRequest>(body) {
            Ok(request) => request,
            Err(_) => {
                let context = best_effort_event_context(body, "http");
                if let Some(response) = record_external_or_500(
                    store,
                    &context,
                    "write",
                    ExternalLifecycleStage::Validation,
                    "failed",
                    "malformed_json",
                    None,
                    None,
                    "memory",
                    "http",
                    1,
                ) {
                    return response;
                }
                return (
                    400,
                    serde_json::json!({ "error": "invalid memory batch" }).to_string(),
                );
            }
        };
        if let Some(item) = request
            .items
            .iter()
            .find(|item| claims_reserved_adapt_authority(item))
        {
            let context = MemoryEventContext::new(&item.client)
                .with_session(&item.session_id)
                .with_turn(&item.turn_id)
                .with_trace(&item.trace_id);
            if let Some(response) = record_external_or_500(
                store,
                &context,
                "write",
                ExternalLifecycleStage::Validation,
                "failed",
                RESERVED_ADAPT_ADMISSION_REASON,
                Some(&format!("batch/{}", request.batch_id)),
                Some(&item.scope),
                "memory",
                "http",
                1,
            ) {
                return response;
            }
            return (
                403,
                serde_json::json!({
                    "error": "reserved Adapt authority requires verified native apply",
                    "code": RESERVED_ADAPT_ADMISSION_REASON,
                })
                .to_string(),
            );
        }
        let context = request
            .items
            .first()
            .map(|item| {
                MemoryEventContext::new(&item.client)
                    .with_session(&item.session_id)
                    .with_turn(&item.turn_id)
                    .with_trace(&item.trace_id)
            })
            .unwrap_or_else(|| MemoryEventContext::new("http"));
        return match store.try_put_batch(&request) {
            Ok(receipt) => {
                if receipt.inserted == 0 {
                    for item in &request.items {
                        let item_context = MemoryEventContext::new(&item.client)
                            .with_session(&item.session_id)
                            .with_turn(&item.turn_id)
                            .with_trace(&item.trace_id);
                        let memory_id = format!(
                            "{}/{}",
                            crate::scope::normalize_scope(&item.scope),
                            item.name
                        );
                        if let Some(response) = record_external_or_500(
                            store,
                            &item_context,
                            "write",
                            ExternalLifecycleStage::Commit,
                            "skipped",
                            "idempotent_duplicate",
                            Some(&memory_id),
                            Some(&item.scope),
                            &item.artifact_family,
                            &item.producer,
                            1,
                        ) {
                            return response;
                        }
                    }
                }
                let status = if receipt.inserted == 0 { 200 } else { 201 };
                match serde_json::to_string(&receipt) {
                    Ok(payload) => (status, payload),
                    Err(_) => (
                        500,
                        serde_json::json!({ "error": "memory batch receipt serialization failed" })
                            .to_string(),
                    ),
                }
            }
            Err(error) => {
                let (http_status, stage, status, reason) = match error {
                    MemoryBatchError::Invalid(_) => (
                        400,
                        ExternalLifecycleStage::Validation,
                        "failed",
                        "invalid_batch",
                    ),
                    MemoryBatchError::Conflict => (
                        409,
                        ExternalLifecycleStage::Validation,
                        "failed",
                        "batch_conflict",
                    ),
                    MemoryBatchError::Persist(ref message)
                        if message.contains("embed") || message.contains("writes disabled") =>
                    {
                        (
                            500,
                            ExternalLifecycleStage::Embedding,
                            "unavailable",
                            "embedding_unavailable",
                        )
                    }
                    MemoryBatchError::Persist(_) => (
                        500,
                        ExternalLifecycleStage::Commit,
                        "failed",
                        "commit_failed",
                    ),
                };
                if let Some(response) = record_external_or_500(
                    store,
                    &context,
                    "write",
                    stage,
                    status,
                    reason,
                    Some(&format!("batch/{}", request.batch_id)),
                    None,
                    "memory",
                    "http",
                    request.items.len().max(1),
                ) {
                    return response;
                }
                let message = if http_status == 409 {
                    "batch_id conflicts with an existing canonical request"
                } else if http_status == 400 {
                    "invalid memory batch"
                } else {
                    "memory batch storage unavailable"
                };
                (
                    http_status,
                    serde_json::json!({ "error": message }).to_string(),
                )
            }
        };
    }
    if method == "POST" && path == "/put" {
        let v = match json_body(body) {
            Ok(v) => v,
            Err(resp) => {
                let context = best_effort_event_context(body, "http");
                if let Some(response) = record_external_or_500(
                    store,
                    &context,
                    "write",
                    ExternalLifecycleStage::Validation,
                    "failed",
                    "malformed_json",
                    None,
                    None,
                    "memory",
                    "http",
                    1,
                ) {
                    return response;
                }
                return resp;
            }
        };
        let context = event_context(&v, "http");
        let lifecycle = match lifecycle_input_from_json(&v) {
            Ok(mut lifecycle) => {
                public_write_guard_defaults(&mut lifecycle);
                lifecycle
            }
            Err(error) => return (400, serde_json::json!({"error": error}).to_string()),
        };
        if let Err(error) = lifecycle.validate() {
            return (400, serde_json::json!({"error": error}).to_string());
        }
        let name = v.get("name").and_then(|x| x.as_str()).unwrap_or("").trim();
        let content = v
            .get("content")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim();
        if name.is_empty() || content.is_empty() {
            if let Some(response) = record_external_or_500(
                store,
                &context,
                "write",
                ExternalLifecycleStage::Validation,
                "failed",
                "invalid_request",
                None,
                None,
                "memory",
                "http",
                1,
            ) {
                return response;
            }
            return (400, "{\"error\":\"name and content required\"}".into());
        }
        if content.chars().count() > MAX_CONTENT_CHARS {
            if let Some(response) = record_external_or_500(
                store,
                &context,
                "write",
                ExternalLifecycleStage::Validation,
                "failed",
                "content_too_large",
                None,
                None,
                "memory",
                "http",
                1,
            ) {
                return response;
            }
            return (413, "{\"error\":\"content too large\"}".into());
        }
        let scope = v
            .get("scope")
            .and_then(|x| x.as_str())
            .unwrap_or("proposed");
        if let Err(message) = crate::scope::validate_write_scope(scope) {
            if let Some(response) = record_external_or_500(
                store,
                &context,
                "write",
                ExternalLifecycleStage::Validation,
                "failed",
                "invalid_scope",
                None,
                Some(scope),
                "memory",
                "http",
                1,
            ) {
                return response;
            }
            return (400, serde_json::json!({ "error": message }).to_string());
        }
        let tier = match v.get("tier").and_then(|x| x.as_str()).unwrap_or("Working") {
            t if t.eq_ignore_ascii_case("working") => rightkit_memory_core::MemoryTier::Working,
            t if t.eq_ignore_ascii_case("episodic") => rightkit_memory_core::MemoryTier::Episodic,
            _ => rightkit_memory_core::MemoryTier::Semantic,
        };
        let artifact_family = v
            .get("artifactFamily")
            .and_then(|x| x.as_str())
            .unwrap_or("memory")
            .trim();
        let producer = v
            .get("producer")
            .and_then(|x| x.as_str())
            .unwrap_or("manual")
            .trim();
        let record_type = v
            .get("recordType")
            .and_then(|x| x.as_str())
            .unwrap_or("memory")
            .trim();
        let memory_id = format!("{}/{}", crate::scope::normalize_scope(scope), name);
        return match store.try_put_attributed_lifecycle_observed(
            crate::store::PutRecord {
                name,
                content,
                scope,
                tier,
            },
            artifact_family,
            producer,
            record_type,
            &context,
            &lifecycle,
        ) {
            Ok(id) if id != memory_id => (200, crate::store::joined_answer(&id).to_string()),
            Ok(id) => {
                // Recall admits A1..A5 only, and an unspecified authority
                // defaults to A0 — so the default write is invisible to the
                // default read, and a bare `{"put": id}` gave no sign of it.
                // Say it at the point of writing rather than leaving the
                // caller to discover an empty recall later.
                let recall_eligible = matches!(
                    lifecycle.authority.as_deref(),
                    Some("A1") | Some("A2") | Some("A3") | Some("A4") | Some("A5")
                );
                let mut body = serde_json::json!({ "put": id, "recallEligible": recall_eligible });
                if !recall_eligible {
                    body["note"] = serde_json::json!(format!(
                        "stored at authority {}; recall admits A1..A5, so this row will not be recalled",
                        lifecycle.authority.as_deref().unwrap_or("A0")
                    ));
                }
                (200, body.to_string())
            }
            Err(e) if e.starts_with("memory write attribution") => {
                if let Some(response) = record_external_or_500(
                    store,
                    &context,
                    "write",
                    ExternalLifecycleStage::Validation,
                    "failed",
                    "invalid_attribution",
                    Some(&memory_id),
                    Some(scope),
                    "memory",
                    "http",
                    1,
                ) {
                    return response;
                }
                (400, serde_json::json!({ "error": e }).to_string())
            }
            Err(e) => {
                let (stage, status, reason) =
                    if e.contains("embed") || e.contains("writes disabled") {
                        (
                            ExternalLifecycleStage::Embedding,
                            "unavailable",
                            "embedding_unavailable",
                        )
                    } else {
                        (ExternalLifecycleStage::Commit, "failed", "commit_failed")
                    };
                if let Some(response) = record_external_or_500(
                    store,
                    &context,
                    "write",
                    stage,
                    status,
                    reason,
                    Some(&memory_id),
                    Some(scope),
                    if crate::context_telemetry::registered_artifact_family(artifact_family) {
                        artifact_family
                    } else {
                        "memory"
                    },
                    if producer.is_empty() {
                        "http"
                    } else {
                        producer
                    },
                    1,
                ) {
                    return response;
                }
                (500, serde_json::json!({ "error": e }).to_string())
            }
        };
    }
    if method == "POST" && path == "/remember" {
        let v = match json_body(body) {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        let content = v.get("content").and_then(Value::as_str).unwrap_or("");
        if content.trim().is_empty() {
            return (400, "{\"error\":\"content required\"}".into());
        }
        if content.chars().count() > MAX_CONTENT_CHARS {
            return (413, "{\"error\":\"content too large\"}".into());
        }
        if let Err(error) =
            crate::memory_provenance::from_request(v.get("ownerKey").and_then(Value::as_str))
        {
            return (
                403,
                serde_json::json!({"code": "owner_key_invalid", "error": error}).to_string(),
            );
        }
        let text = |key: &str| v.get(key).and_then(Value::as_str);
        let private = match crate::authorization::session_named_caller() {
            Ok(named) => named.is_some() || text("memoryCaller").is_some(),
            Err(denial) => {
                return (
                    403,
                    serde_json::json!({"error": denial.to_string()}).to_string(),
                );
            }
        };
        let invalid = text("scope")
            .map(|scope| crate::cli::write_scope_for(private, scope).map(drop))
            .transpose()
            .err()
            .or_else(|| {
                text("tier").and_then(|tier| {
                    crate::cli::memory_tier_from_name(&tier.to_lowercase())
                        .is_none()
                        .then(|| format!("unknown tier `{tier}`"))
                })
            })
            .or_else(|| {
                text("name").and_then(|name| crate::cli::validate_memory_name(name.trim()).err())
            });
        if let Some(error) = invalid {
            return (400, serde_json::json!({ "error": error }).to_string());
        }
        return match crate::cli::push_memory_into(store, &v) {
            Ok(answer) => (200, answer.to_string()),
            Err(error) => remember_failure(error),
        };
    }
    if method == "POST" && path == "/remember_consolidated" {
        let v = match json_body(body) {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        let name = v.get("name").and_then(Value::as_str).unwrap_or("").trim();
        let content = v
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if name.is_empty() || content.is_empty() {
            return (400, "{\"error\":\"name and content required\"}".into());
        }
        if content.chars().count() > MAX_CONTENT_CHARS {
            return (413, "{\"error\":\"content too large\"}".into());
        }
        let keywords = v
            .get("keywords")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let threshold = v.get("threshold").and_then(Value::as_f64).unwrap_or(0.0);
        let scope = v.get("scope").and_then(Value::as_str);
        let entry = store.remember_consolidated(name, content, keywords, threshold, scope);
        let response = match entry {
            Some(entry) => {
                let id = entry.id.clone();
                serde_json::json!({"id": id, "consolidated": true, "entry": entry})
            }
            None => serde_json::json!({"id": null, "consolidated": false}),
        };
        return (200, response.to_string());
    }
    if method == "POST" && path == "/delete" {
        let v = match json_body(body) {
            Ok(v) => v,
            Err(resp) => {
                let context = best_effort_event_context(body, "http");
                if let Some(response) = record_external_or_500(
                    store,
                    &context,
                    "delete",
                    ExternalLifecycleStage::Validation,
                    "failed",
                    "malformed_json",
                    None,
                    None,
                    "memory",
                    "http",
                    1,
                ) {
                    return response;
                }
                return resp;
            }
        };
        let context = event_context(&v, "http");
        let id = v.get("id").and_then(|x| x.as_str()).unwrap_or("").trim();
        if id.is_empty() {
            if let Some(response) = record_external_or_500(
                store,
                &context,
                "delete",
                ExternalLifecycleStage::Validation,
                "failed",
                "missing_id",
                None,
                None,
                "memory",
                "http",
                1,
            ) {
                return response;
            }
            return (400, "{\"error\":\"missing id\"}".into());
        }
        return match store.try_delete_observed(id, &context) {
            Ok(true) => (200, serde_json::json!({ "deleted": true }).to_string()),
            Ok(false) => {
                if let Some(response) = record_external_or_500(
                    store,
                    &context,
                    "delete",
                    ExternalLifecycleStage::Commit,
                    "empty",
                    "target_not_found",
                    Some(id),
                    None,
                    "memory",
                    "http",
                    0,
                ) {
                    return response;
                }
                (404, serde_json::json!({ "deleted": false }).to_string())
            }
            Err(e) => {
                if let Some(response) = record_external_or_500(
                    store,
                    &context,
                    "delete",
                    ExternalLifecycleStage::Commit,
                    "failed",
                    "commit_failed",
                    Some(id),
                    None,
                    "memory",
                    "http",
                    1,
                ) {
                    return response;
                }
                (500, serde_json::json!({ "error": e }).to_string())
            }
        };
    }
    if method == "POST" && path == "/list" {
        let v = match json_body(body) {
            Ok(v) => v,
            Err(resp) => {
                let context = best_effort_event_context(body, "http");
                if let Some(response) = record_external_or_500(
                    store,
                    &context,
                    "read",
                    ExternalLifecycleStage::Provider,
                    "failed",
                    "malformed_json",
                    None,
                    None,
                    "memory",
                    "http",
                    1,
                ) {
                    return response;
                }
                return resp;
            }
        };
        let context = event_context(&v, "http");
        let scope = v
            .get("scope")
            .and_then(|x| x.as_str())
            .filter(|s| !s.trim().is_empty());
        let response_version = v
            .get("responseVersion")
            .or_else(|| v.get("response_version"))
            .and_then(Value::as_u64)
            .unwrap_or(1);
        let limit = v
            .get("limit")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(256);
        if response_version == 2 && (limit == 0 || limit > 1_000) {
            return (
                400,
                serde_json::json!({"error":"limit must be between 1 and 1000"}).to_string(),
            );
        }
        let (listed, completeness) = match if response_version == 2 {
            store
                .try_list_bounded(scope, None, limit)
                .map(|page| (page.items, Some(page.completeness)))
        } else {
            store.try_list(scope).map(|items| (items, None))
        } {
            Ok(result) => result,
            Err(error) => {
                if let Some(response) = record_external_or_500(
                    store,
                    &context,
                    "read",
                    ExternalLifecycleStage::Provider,
                    "failed",
                    "provider_failed",
                    None,
                    scope,
                    "memory",
                    "http",
                    1,
                ) {
                    return response;
                }
                return (500, serde_json::json!({ "error": error }).to_string());
            }
        };
        let rows: Vec<serde_json::Value> = listed
            .into_iter()
            .map(|(id, tier, chars, access, inject)| {
                serde_json::json!({"id": id, "tier": tier, "chars": chars,
                                   "access": access, "inject": inject})
            })
            .collect();
        let (status, reason) = if rows.is_empty() {
            ("empty", "no_results")
        } else {
            ("success", "results_returned")
        };
        if let Some(response) = record_external_or_500(
            store,
            &context,
            "read",
            ExternalLifecycleStage::Provider,
            status,
            reason,
            None,
            scope,
            "memory",
            "http",
            rows.len(),
        ) {
            return response;
        }
        return if response_version == 2 {
            let Some(completeness) = completeness else {
                return (
                    500,
                    serde_json::json!({ "error": "V2 list is missing completeness" }).to_string(),
                );
            };
            (
                200,
                serde_json::json!({
                    "schemaVersion": 2,
                    "items": rows,
                    "completeness": completeness,
                })
                .to_string(),
            )
        } else {
            (200, serde_json::Value::Array(rows).to_string())
        };
    }
    if method == "POST" && path == "/scopes" {
        return (
            200,
            serde_json::to_string(&store.scopes()).unwrap_or_else(|_| "[]".into()),
        );
    }
    if method == "POST" && path == "/get" {
        let v = match json_body(body) {
            Ok(v) => v,
            Err(resp) => {
                let context = best_effort_event_context(body, "http");
                if let Some(response) = record_external_or_500(
                    store,
                    &context,
                    "read",
                    ExternalLifecycleStage::Provider,
                    "failed",
                    "malformed_json",
                    None,
                    None,
                    "memory",
                    "http",
                    1,
                ) {
                    return response;
                }
                return resp;
            }
        };
        let context = event_context(&v, "http");
        let id = v.get("id").and_then(|x| x.as_str()).unwrap_or("").trim();
        if id.is_empty() {
            if let Some(response) = record_external_or_500(
                store,
                &context,
                "read",
                ExternalLifecycleStage::Provider,
                "failed",
                "missing_id",
                None,
                None,
                "memory",
                "http",
                1,
            ) {
                return response;
            }
            return (400, "{\"error\":\"missing id\"}".into());
        }
        return match store.get_full_observed(id, &context) {
            Ok((content, access_count)) => match store.lifecycle_json_for(id) {
                Ok(lifecycle) => (
                    200,
                    serde_json::json!({"id": id, "content": content, "access_count": access_count, "lifecycle": lifecycle})
                        .to_string(),
                ),
                Err(error) => (500, serde_json::json!({"error": error}).to_string()),
            },
            Err(e) => {
                let (http_status, status, reason) = if e.starts_with("no memory with id ") {
                    (404, "empty", "target_not_found")
                } else {
                    (500, "failed", "provider_failed")
                };
                if let Some(response) = record_external_or_500(
                    store,
                    &context,
                    "read",
                    ExternalLifecycleStage::Provider,
                    status,
                    reason,
                    Some(id),
                    None,
                    "memory",
                    "http",
                    usize::from(http_status != 404),
                ) {
                    return response;
                }
                (http_status, serde_json::json!({ "error": e }).to_string())
            }
        };
    }
    if method == "GET" && path == "/health" {
        return (200, store.health_json().to_string());
    }
    let v = if method == "POST" {
        match json_body(body) {
            Ok(v) => v,
            Err(resp) => return resp,
        }
    } else {
        serde_json::Value::Null
    };
    if method == "POST" && path == "/scratchpad" {
        return (200, crate::scratchpad::handle(&v).to_string());
    }
    if method == "POST" && path == "/scratchpad/session-close" {
        let session = v
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let (status, body) = crate::scratchpad::close_response(session);
        return (status, body.to_string());
    }
    if method == "POST" && path == "/recall" {
        let query = v.get("query").and_then(|x| x.as_str()).unwrap_or("").trim();
        if query.is_empty() {
            return (400, "{\"error\":\"query required\"}".to_string());
        }
        if query.chars().count() > MAX_QUERY_CHARS {
            return (413, "{\"error\":\"query too large\"}".to_string());
        }
        let client = v
            .get("client")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim();
        if client.is_empty() || client.eq_ignore_ascii_case("unknown") {
            return (
                400,
                "{\"error\":\"client attribution required\"}".to_string(),
            );
        }
        let k = v.get("k").and_then(|x| x.as_u64()).unwrap_or(6);
        if k == 0 || k > MAX_RECALL_K {
            return (
                400,
                "{\"error\":\"k must be between 1 and 50\"}".to_string(),
            );
        }
        let k = k as usize;
        let bounded_budget = |key: &str, default: usize, max: usize| {
            let value = v
                .get(key)
                .and_then(|x| x.as_u64())
                .map(|x| x as usize)
                .unwrap_or(default);
            if !(80..=max).contains(&value) {
                Err((
                    400,
                    serde_json::json!({"error": format!("{key} must be between 80 and {max}")})
                        .to_string(),
                ))
            } else {
                Ok(value)
            }
        };
        let preview_chars = match bounded_budget("preview_chars", 240, 400) {
            Ok(value) => value,
            Err(response) => return response,
        };
        let top_preview_chars = match bounded_budget("top_preview_chars", 400, 600) {
            Ok(value) => value,
            Err(response) => return response,
        };
        if top_preview_chars < preview_chars {
            return (
                400,
                "{\"error\":\"top_preview_chars must be >= preview_chars\"}".to_string(),
            );
        }
        let default_total = top_preview_chars + k.saturating_sub(1) * preview_chars;
        let total_preview_chars =
            match bounded_budget("total_preview_chars", default_total.min(4000), 4000) {
                Ok(value) => value,
                Err(response) => return response,
            };
        let observe = v.get("observe").and_then(|x| x.as_bool()).unwrap_or(true);
        let traffic_class = v
            .get("traffic_class")
            .and_then(|x| x.as_str())
            .unwrap_or("production")
            .trim();
        if traffic_class.is_empty() || traffic_class.chars().count() > 64 {
            return (400, "{\"error\":\"invalid traffic_class\"}".to_string());
        }
        let production_traffic = traffic_class.eq_ignore_ascii_case("production");
        let explicit_smoke = match v.get("context_source") {
            None => false,
            Some(value) => match value.as_str() {
                Some(marker) if marker.trim().eq_ignore_ascii_case("smoke") => true,
                _ => {
                    return (
                        400,
                        "{\"error\":\"context_source must be smoke when present\"}".to_string(),
                    );
                }
            },
        };
        let normalized_client = client.to_ascii_lowercase();
        let smoke_client = matches!(
            normalized_client.as_str(),
            "smoke" | "spotcheck" | "smoke-spotcheck"
        );
        let smoke_sink = explicit_smoke || smoke_client;
        if smoke_sink && (observe || production_traffic) {
            return (
                400,
                "{\"error\":\"smoke recall requires observe=false and nonproduction traffic_class\"}"
                    .to_string(),
            );
        }
        if !observe
            && (v.get("traffic_class").and_then(|x| x.as_str()).is_none() || production_traffic)
        {
            return (
                400,
                "{\"error\":\"observe=false requires explicit nonproduction traffic_class\"}"
                    .to_string(),
            );
        }
        let scope = v.get("scope").and_then(|x| x.as_str()).map(normalize_scope);
        let mut chain = match &scope {
            Some(s) => scope_chain(s, &store.scopes()),
            None => Vec::new(),
        };
        for c in str_list(&v, "cross") {
            if !chain.contains(&c) {
                chain.push(c);
            }
        }
        let bounded_taste_count = |key: &str, default: usize, max: usize| {
            let value = v
                .get(key)
                .and_then(Value::as_u64)
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(default);
            (value <= max).then_some(value).ok_or_else(|| {
                (
                    400,
                    serde_json::json!({"error": format!("{key} must be between 0 and {max}")})
                        .to_string(),
                )
            })
        };
        let taste_core_records = match bounded_taste_count("taste_max_core", 2, 4) {
            Ok(value) => value,
            Err(response) => return response,
        };
        let taste_scoped_records = match bounded_taste_count("taste_max_scoped", 4, 16) {
            Ok(value) => value,
            Err(response) => return response,
        };
        let model = match v.get("model") {
            None => None,
            Some(Value::String(value))
                if !value.trim().is_empty() && value.chars().count() <= 200 =>
            {
                Some(value.trim().to_string())
            }
            Some(_) => return (400, "{\"error\":\"invalid model dimension\"}".into()),
        };
        let machine = match v.get("machine") {
            None => None,
            Some(Value::String(value))
                if !value.trim().is_empty() && value.chars().count() <= 200 =>
            {
                Some(value.trim().to_string())
            }
            Some(_) => return (400, "{\"error\":\"invalid machine identity\"}".into()),
        };
        let mut raw_dimensions = BTreeMap::new();
        if let Some(dimensions) = v.get("dimensions") {
            let Some(dimensions) = dimensions.as_object() else {
                return (400, "{\"error\":\"dimensions must be an object\"}".into());
            };
            for (key, value) in dimensions {
                let Some(value) = value.as_str() else {
                    return (
                        400,
                        "{\"error\":\"dimension values must be strings\"}".into(),
                    );
                };
                let normalized_key = key.trim().to_ascii_lowercase();
                if normalized_key.is_empty() || raw_dimensions.contains_key(&normalized_key) {
                    return (
                        400,
                        serde_json::json!({"error": format!("duplicate normalized Taste dimension: {normalized_key}")})
                            .to_string(),
                    );
                }
                raw_dimensions.insert(normalized_key, value.trim().to_string());
            }
        }
        for (key, value) in [("client", Some(client)), ("model", model.as_deref())] {
            let Some(value) = value else { continue };
            if raw_dimensions
                .get(key)
                .is_some_and(|declared| !declared.eq_ignore_ascii_case(value))
            {
                return (
                    400,
                    serde_json::json!({"error": format!("{key} dimension conflicts with request attribution")})
                        .to_string(),
                );
            }
            raw_dimensions.insert(key.into(), value.into());
        }
        let taste_dimensions = match rightkit_adapt::scope::ScopeDimensions::normalize(
            &raw_dimensions,
        ) {
            Ok(dimensions) => dimensions,
            Err(error) => return (
                400,
                serde_json::json!({"error": format!("invalid Taste scope dimensions: {error}")})
                    .to_string(),
            ),
        };
        let mut allowed_taste_scopes = if chain.is_empty() {
            vec!["global".to_string()]
        } else {
            chain.clone()
        };
        allowed_taste_scopes.sort();
        allowed_taste_scopes.dedup();
        let delivery_timestamp = crate::time::now_iso();
        let taste_request_id = format!(
            "taste-request-{}-{}",
            crate::time::now_millis(),
            TASTE_REQUEST_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let (inventory, delivery_plan) = match crate::adapt_service::select(
            store,
            &rightkit_adapt::delivery::PreferenceDeliveryContextV1 {
                allowed_scopes: allowed_taste_scopes,
                dimensions: taste_dimensions,
                machine,
                max_core_records: taste_core_records,
                max_scoped_records: taste_scoped_records,
                max_total_records: k,
                max_rendered_chars: total_preview_chars,
                timestamp: delivery_timestamp,
                session_id: v
                    .get("session")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .into(),
                trace_id: v
                    .get("trace_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .into(),
                request_id: taste_request_id,
                client: client.into(),
                model,
            },
        ) {
            Ok(value) => value,
            Err(error) => {
                return (
                    503,
                    json!({"error":"adapt_delivery_unavailable","detail":error}).to_string(),
                );
            }
        };
        let mut full_chars = 0usize;
        let mut injected_chars = 0usize;
        let mut remaining_preview_chars = total_preview_chars;
        let mut hits = Vec::with_capacity(k);
        let mut seen_ids = HashSet::new();
        for delivered in delivery_plan.delivered {
            let Some(memory_id) = inventory.memory_id_for_record(&delivered.record_id) else {
                return (
                    500,
                    "{\"error\":\"selected Taste record lost its Cortex binding\"}".into(),
                );
            };
            let chars = delivered.rule.chars().count();
            full_chars += chars;
            injected_chars += chars;
            remaining_preview_chars = remaining_preview_chars.saturating_sub(chars);
            seen_ids.insert(memory_id.to_string());
            hits.push(serde_json::json!({
                "id": memory_id,
                "skel": delivered.rule,
                "type": "taste_preference",
                "scope": inventory.scope_for_record(&delivered.record_id).unwrap_or("global"),
                "kind": "taste_preference",
                "score": 1.0,
                "cos": 1.0,
                "origin": "taste",
                "delivery_receipt": delivered.receipt,
            }));
        }
        let generic_slots = k.saturating_sub(hits.len());
        let generic_candidates = if generic_slots == 0 {
            Vec::new()
        } else {
            store.recall_scored_detailed(
                query,
                generic_slots
                    .saturating_add(inventory.memory_ids.len())
                    .saturating_add(1),
                &chain,
            )
        };
        let generic_considered = generic_candidates.len();
        let mut generic_rank = 0usize;
        for hit in generic_candidates {
            if hits.len() >= k || inventory.memory_ids.contains(&hit.entry.id) {
                continue;
            }
            let e = hit.entry;
            let cos = hit.score;
            // Graduated top-1 (2026-07-05, E6): the top hit gets a bigger inline budget
            // ONLY when strongly relevant (cos >= 0.55, above the hook's 0.40 floor) —
            // usefulness delivered inline beats the fetch loop's friction, but an
            // out-of-domain top-1 must not inject a large irrelevant block.
            if remaining_preview_chars == 0 {
                break;
            }
            let desired = if generic_rank == 0 && cos >= 0.55 {
                top_preview_chars
            } else {
                preview_chars
            };
            let budget = desired.min(remaining_preview_chars);
            let skel = preview(&e.content, budget);
            full_chars += e.content.chars().count();
            let actual = skel.chars().count();
            injected_chars += actual;
            remaining_preview_chars = remaining_preview_chars.saturating_sub(actual);
            if !seen_ids.insert(e.id.clone()) {
                continue;
            }
            hits.push(serde_json::json!({
                "id": e.id, "skel": skel, "type": "memory",
                "scope": e.scope_id, "kind": "memory", "score": cos, "cos": cos,
                "origin": hit.origin,
            }));
            generic_rank += 1;
        }
        let ids: Vec<String> = hits
            .iter()
            .filter_map(|h| h.get("id").and_then(|x| x.as_str()).map(String::from))
            .collect();
        if observe {
            let context = event_context(&v, client);
            if let Err(e) = store.record_injections_observed(&ids, &context) {
                return (500, serde_json::json!({ "error": e }).to_string());
            }
        }
        let replay_hits = serde_json::Value::Array(
            hits.iter()
                .map(|hit| {
                    serde_json::json!({
                        "id": hit.get("id").and_then(|v| v.as_str()).unwrap_or(""),
                        "score": hit.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0),
                        "origin": hit.get("origin").and_then(|v| v.as_str()).unwrap_or("semantic"),
                    })
                })
                .collect(),
        )
        .to_string();
        let log_result = store.log_recall_with_replay_to(crate::store::LogRecallWithReplayToArgs {
            sink: if smoke_sink {
                crate::memdb::RecallLogSink::Smoke
            } else {
                crate::memdb::RecallLogSink::Production
            },
            ts: &crate::time::now_iso(),
            scope: scope.as_deref(),
            query_chars: query.chars().count(),
            hit_count: hits.len(),
            full_chars,
            injected_chars,
            source: "serve",
            query_preview: Some(&query.chars().take(120).collect::<String>()),
            client: Some(client),
            session_id: v.get("session").and_then(|x| x.as_str()),
            cwd_scope: v.get("cwd").and_then(|x| x.as_str()),
            hook_event: v.get("hook_event").and_then(|x| x.as_str()),
            trace_id: v.get("trace_id").and_then(|x| x.as_str()),
            client_visibility: v.get("client_visibility").and_then(|x| x.as_str()),
            traffic_class,
            candidate_hits: &replay_hits,
            admitted_hits: &replay_hits,
        });
        if smoke_sink {
            if let Err(error) = log_result {
                return (
                    500,
                    serde_json::json!({
                        "error": "smoke recall telemetry persistence failed",
                        "detail": error,
                    })
                    .to_string(),
                );
            }
        }
        // Delivery is only true once every other fallible pre-response step
        // has succeeded. Persist the complete decision immediately before the
        // response; a receipt failure still fails the request.
        if let Err(error) = store.persist_taste_delivery_receipts(
            &inventory,
            &delivery_plan.receipts,
            &crate::store::TasteDeliveryAttributionV1 {
                client: client.into(),
                session_id: v
                    .get("session")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .into(),
                turn_id: v.get("turn_id").and_then(Value::as_str).map(str::to_string),
                trace_id: v
                    .get("trace_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .into(),
                traffic_class: traffic_class.into(),
            },
        ) {
            return (
                500,
                serde_json::json!({"error": "Taste receipt persistence failed", "detail": error})
                    .to_string(),
            );
        }
        let response_version = v
            .get("responseVersion")
            .or_else(|| v.get("response_version"))
            .and_then(Value::as_u64)
            .unwrap_or(1);
        let mut completeness = if hits.len() >= k || generic_considered > generic_rank {
            crate::store::CortexCompletenessV1::lower_bound(
                "ceiling_truncated",
                hits.len().saturating_add(1),
                hits.len(),
                1,
            )
        } else {
            crate::store::CortexCompletenessV1::exact(hits.len(), hits.len(), 0)
        };
        if remaining_preview_chars == 0 && generic_considered > generic_rank {
            completeness.state = crate::store::CortexCompletenessState::LowerBound;
            completeness.counts_exact = false;
            if !completeness
                .causes
                .iter()
                .any(|cause| cause == "preview_budget_exhausted")
            {
                completeness
                    .causes
                    .push("preview_budget_exhausted".to_owned());
            }
        }
        if hits.is_empty()
            && store.last_recall_status().as_deref() == Some("insufficient_confidence")
        {
            (
                200,
                serde_json::json!({
                    "status": "insufficient_confidence",
                    "hits": [],
                    "completeness": completeness,
                })
                .to_string(),
            )
        } else if response_version == 2 {
            (
                200,
                serde_json::json!({
                    "schemaVersion": 2,
                    "hits": hits,
                    "completeness": completeness,
                })
                .to_string(),
            )
        } else {
            (
                200,
                serde_json::to_string(&hits).unwrap_or_else(|_| "[]".into()),
            )
        }
    } else if method == "POST" && path == "/search" {
        let query = v.get("query").and_then(Value::as_str).unwrap_or("").trim();
        if query.is_empty() {
            return (400, "{\"error\":\"query required\"}".to_string());
        }
        if query.chars().count() > MAX_QUERY_CHARS {
            return (413, "{\"error\":\"query too large\"}".to_string());
        }
        let limit = v
            .get("limit")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(6);
        let rows = store.search(query, limit);
        (
            200,
            serde_json::to_string(&rows).unwrap_or_else(|_| "[]".to_string()),
        )
    } else if method == "POST" && path == "/activity" {
        let timestamp = v
            .get("timestamp")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(crate::time::now_iso);
        let scope = v.get("scope").and_then(Value::as_str);
        let query_chars = v
            .get("query_chars")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0);
        let hit_count = v
            .get("hit_count")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0);
        let full_chars = v
            .get("full_chars")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0);
        let injected_chars = v
            .get("injected_chars")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0);
        let source = v.get("source").and_then(Value::as_str).unwrap_or("http");
        let query_excerpt = v.get("query_excerpt").and_then(Value::as_str);
        let client = v.get("client").and_then(Value::as_str);
        let model = v.get("model").and_then(Value::as_str);
        let session = v.get("session").and_then(Value::as_str);
        let task = v.get("task").and_then(Value::as_str);
        let turn = v.get("turn").and_then(Value::as_str);
        let actor = v.get("actor").and_then(Value::as_str);
        let traffic_class = v
            .get("mode")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .unwrap_or("production");
        let replay_hits = v.get("replay_hits").and_then(Value::as_str).unwrap_or("[]");
        let replay_context = v
            .get("replay_context")
            .and_then(Value::as_str)
            .unwrap_or(replay_hits);
        match store.log_recall_with_replay_to(crate::store::LogRecallWithReplayToArgs {
            sink: crate::memdb::RecallLogSink::Production,
            ts: &timestamp,
            scope,
            query_chars,
            hit_count,
            full_chars,
            injected_chars,
            source,
            query_preview: query_excerpt,
            client,
            session_id: session,
            cwd_scope: task,
            hook_event: turn,
            trace_id: actor,
            client_visibility: model.or(actor),
            traffic_class,
            candidate_hits: replay_hits,
            admitted_hits: replay_context,
        }) {
            Ok(()) => (200, "{\"ok\":true}".to_string()),
            Err(error) => (500, serde_json::json!({"error": error}).to_string()),
        }
    } else if method == "POST" && path == "/policy/assign" {
        let session = v
            .get("session")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let client = v
            .get("client")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let policy_version = v
            .get("policy_version")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let control_pct = v
            .get("control_pct")
            .and_then(|value| value.as_u64())
            .unwrap_or(10);
        let task_class = v
            .get("task_class")
            .and_then(|value| value.as_str())
            .filter(|value| {
                matches!(
                    *value,
                    "user_prompt_recall" | "code" | "research" | "writing" | "other"
                )
            })
            .unwrap_or("unknown");
        if control_pct > 100 {
            return (
                400,
                "{\"error\":\"control_pct must be between 0 and 100\"}".into(),
            );
        }
        match store.assign_context_policy(
            session,
            client,
            policy_version,
            control_pct as u8,
            task_class,
        ) {
            Ok(cohort) => (
                200,
                serde_json::json!({
                    "cohort": cohort,
                    "policy_version": policy_version,
                    "control_pct": control_pct,
                    "task_class": task_class,
                })
                .to_string(),
            ),
            Err(error) => (400, serde_json::json!({ "error": error }).to_string()),
        }
    } else if method == "POST" && path == "/curate" {
        let today = v
            .get("today")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| crate::time::now_iso().chars().take(10).collect());
        let context = event_context(&v, "curate");
        match store.dream_now_observed(&today, &context) {
            Ok(status) => (
                200,
                serde_json::json!({
                    "agent_id": status.agent_id,
                    "status": status.status,
                    "model": status.model,
                    "shell_allowed": status.shell_allowed,
                    "read_count": status.read_count,
                    "consolidated_count": status.consolidated_count,
                    "pruned_count": status.pruned_count,
                    "quarantined_count": status.quarantined_count,
                    "duplicate_quarantined_count": status.duplicate_quarantined_count,
                })
                .to_string(),
            ),
            Err(error) => (500, serde_json::json!({ "error": error }).to_string()),
        }
    } else if method == "POST" && path == "/quarantine/list" {
        (
            200,
            serde_json::json!({ "ids": store.quarantined_ids() }).to_string(),
        )
    } else if method == "POST" && path == "/quarantine/restore" {
        let id = match v.get("id").and_then(|value| value.as_str()) {
            Some(id) if !id.trim().is_empty() => id.trim(),
            _ => return (400, "{\"error\":\"missing id\"}".to_string()),
        };
        match store.restore_quarantined(id) {
            Ok(restored) => (
                200,
                serde_json::json!({ "id": id, "restored": restored }).to_string(),
            ),
            Err(error) => (500, serde_json::json!({ "error": error }).to_string()),
        }
    } else if method == "POST" && path == "/add" {
        (
            410,
            "{\"error\":\"/add disabled; use the cortex CLI for file ingestion\"}".to_string(),
        )
    } else if method == "POST" && path == "/use" {
        let id = match v.get("id").and_then(|x| x.as_str()) {
            Some(id) if !id.trim().is_empty() => id.trim(),
            _ => return (400, "{\"error\":\"missing id\"}".to_string()),
        };
        let context = event_context(&v, "http");
        match store.record_use_observed(id, &context) {
            Ok(n) => (200, format!("{{\"ok\":true,\"access_count\":{n}}}")),
            Err(e) => (500, format!("{{\"error\":{:?}}}", e)),
        }
    } else if method == "POST" && path == "/get" {
        let id = match v.get("id").and_then(|x| x.as_str()) {
            Some(id) if !id.trim().is_empty() => id.trim(),
            _ => return (400, "{\"error\":\"missing id\"}".to_string()),
        };
        let context = event_context(&v, "http");
        match store.get_full_observed(id, &context) {
            Ok((content, access_count)) => (
                200,
                serde_json::json!({ "id": id, "content": content, "access_count": access_count })
                    .to_string(),
            ),
            Err(e) => (404, format!("{{\"error\":{:?}}}", e)),
        }
    } else if method == "POST" && path == "/feedback" {
        let trace_id = v
            .get("trace_id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let candidate_id = v
            .get("candidate_id")
            .or_else(|| v.get("id"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let content_sha256 = v
            .get("content_sha256")
            .or_else(|| v.get("sha"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let outcome = match v
            .get("outcome")
            .and_then(|x| x.as_str())
            .map(crate::feedback::parse_outcome)
        {
            Some(Ok(o)) => o,
            _ => {
                return (
                    400,
                    "{\"error\":\"missing or invalid outcome\"}".to_string(),
                );
            }
        };
        let source = crate::feedback::parse_source(
            v.get("source")
                .and_then(|x| x.as_str())
                .unwrap_or("advisory"),
        );
        let verdict_ref = v
            .get("verdict_ref")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string());
        let scope_id = v
            .get("scope")
            .or_else(|| v.get("scope_id"))
            .and_then(|x| x.as_str())
            .unwrap_or("global")
            .to_string();
        let rec = crate::feedback::FeedbackRecord {
            trace_id,
            candidate_id,
            content_sha256,
            outcome,
            source,
            verdict_ref,
            scope_id,
        };
        match store.record_feedback(&rec) {
            Ok(()) => (
                200,
                format!("{{\"ok\":true,\"verified\":{}}}", rec.verified()),
            ),
            Err(e) => (400, format!("{{\"error\":{:?}}}", e)),
        }
    } else if method == "POST" && path == "/context/close-unknown" {
        let observed_since = v
            .get("observed_since")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim();
        let observed_through = v
            .get("observed_through")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim();
        let max_deliveries = v
            .get("max_deliveries")
            .and_then(|x| x.as_u64())
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0);
        match store.close_unresolved_deliveries(observed_since, observed_through, max_deliveries) {
            Ok(closed) => (
                200,
                serde_json::json!({ "ok": true, "closed": closed }).to_string(),
            ),
            Err(error) => (400, serde_json::json!({ "error": error }).to_string()),
        }
    } else if method == "POST" && path == "/verify-memory" {
        // Delivery provenance seal, client-agnostic: does `id` resolve to a real memory row whose
        // current content sha256 equals `sha`? Fail-closed. Both the Claude and Codex delivery
        // carve-outs call this before a memory preview reaches the model, so an unattested/forged
        // `agent_verified` label with content not in the trusted store is dropped. Warm, no `get`.
        let raw_id = v.get("id").and_then(|x| x.as_str()).unwrap_or("").trim();
        let id = raw_id.strip_prefix("memory:role:").unwrap_or(raw_id);
        let sha = v
            .get("sha")
            .or_else(|| v.get("sourceHash"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim();
        let ok =
            !id.is_empty() && sha.len() == 64 && store.content_sha256(id).as_deref() == Some(sha);
        (200, format!("{{\"ok\":{ok}}}"))
    } else {
        (404, "{\"error\":\"unknown\"}".to_string())
    }
}

pub(super) fn write_resident_json(
    path: &std::path::Path,
    endpoint: &str,
    generation: u64,
    started: u64,
) -> std::io::Result<()> {
    let body = json!({
        "pid": std::process::id(),
        "endpoint": endpoint,
        "generation": generation,
        "started": started,
        "ts": now_unix_ms(),
        // Absolute path of the running `membrane` binary, so a caller without `host` on PATH
        // finds the CLI from this file (README "Finding the binary").
        "binary": std::env::current_exe()
            .ok()
            .map(|exe| exe.to_string_lossy().into_owned()),
    });
    rightkit_fs::atomic_write(path, format!("{body}\n").as_bytes()).map_err(std::io::Error::other)
}

pub(super) fn remove_resident_json() {
    let Some(path) = RESIDENT_JSON.get() else {
        return;
    };
    let ours = std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|value| value.get("pid").and_then(Value::as_u64))
        == Some(u64::from(std::process::id()));
    if ours {
        crate::paths::remove_file_reporting(path, "resident.json");
    }
}

pub(super) fn begin_shutdown(lifecycle: &crate::service::LifecycleControl, reason: &str) {
    if !EXIT_WATCHDOG_STARTED.swap(true, Ordering::AcqRel) {
        if let Err(error) = std::thread::Builder::new()
            .name("membrane-exit-watchdog".into())
            .spawn(|| {
                rightkit_wait::named("forced exit grace").settle(FORCED_EXIT_AFTER);
                remove_resident_json();
                std::process::exit(0);
            })
        {
            stderr_line!("membrane exit watchdog did not start: {error}");
        }
    }
    lifecycle.request_drain(Some(reason));
}

pub(super) fn log_parent_end() {
    crate::lifecycle_log::emit(serde_json::json!({
        "event": "membrane_parent_watch_ended",
        "reason": PARENT_STDIN_CLOSED,
    }));
}

pub(super) fn start_watchers(lifecycle: crate::service::LifecycleControl) -> Result<(), String> {
    sys::install_stop_handlers();
    let for_parent = lifecycle.clone();
    rightkit_daemon::private::watch_stdin_eof(move || {
        log_parent_end();
        begin_shutdown(&for_parent, PARENT_STDIN_CLOSED);
    });
    std::thread::Builder::new()
        .name("membrane-stop-signal".into())
        .spawn(move || loop {
            if STOP_REQUESTED.load(Ordering::Acquire) {
                begin_shutdown(&lifecycle, "stop_signal");
                return;
            }
            sys::wait_stop();
        })
        .map_err(|error| format!("start stop-signal watch: {error}"))?;
    Ok(())
}

/// Run the resident for the host app process that holds this process's stdin pipe. The owner lock is taken inside
/// `service::start_resident_engine`, before any store opens; losing it is reported as
/// [`ResidentExit::AlreadyServing`], not an error.
pub fn run_resident() -> Result<ResidentExit, String> {
    let lifecycle = crate::service::LifecycleControl::default();
    start_watchers(lifecycle.clone())?;
    let engine = match crate::service::start_resident_engine(lifecycle) {
        Ok(engine) => engine,
        Err(error)
            if error.starts_with("membrane_engine_already_owned")
                || error == "membrane_resident_already_active" =>
        {
            return Ok(ResidentExit::AlreadyServing);
        }
        Err(error) => return Err(error),
    };
    let served = run(&engine);
    let stopped = engine.stop("resident_exit");
    served.and(stopped).map(|_| ResidentExit::Stopped)
}
