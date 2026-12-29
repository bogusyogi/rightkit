use super::*;

pub fn push_request_control(
    deadline: Deadline,
    cancellation: CancellationToken,
) -> PushRequestControl {
    PushRequestControl {
        deadline,
        cancellation,
    }
}

/// Run one synchronous dispatch with transport-owned Push control.
/// The dispatcher is synchronous, so this request-local binding cannot leak
/// across tasks or survive beyond `dispatch`.
pub fn with_inherited_push_control<T>(
    control: PushRequestControl,
    dispatch: impl FnOnce() -> T,
) -> T {
    struct Restore(Option<PushRequestControl>);
    impl Drop for Restore {
        fn drop(&mut self) {
            INHERITED_PUSH_CONTROL.with(|slot| {
                *slot.borrow_mut() = self.0.take();
            });
        }
    }

    let previous = INHERITED_PUSH_CONTROL.with(|slot| slot.replace(Some(control)));
    let _restore = Restore(previous);
    dispatch()
}

pub(crate) fn inherited_push_control() -> Option<PushRequestControl> {
    INHERITED_PUSH_CONTROL.with(|slot| slot.borrow().clone())
}

pub(super) fn str_list(v: &serde_json::Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// Body of a memory with any YAML (`---`) or TOML (`+++`) frontmatter block removed. An unclosed
/// fence falls through to the raw content rather than eating the whole memory.
pub(super) fn strip_frontmatter(content: &str) -> &str {
    for fence in ["---", "+++"] {
        if let Some(rest) = content.strip_prefix(&format!("{fence}\n")) {
            if let Some(end) = rest.find(&format!("\n{fence}")) {
                return rest[end + fence.len() + 1..].trim_start_matches('\n');
            }
        }
    }
    content
}

/// Injection preview: first ~`max` chars of real prose. Skips frontmatter, HTML comments, blank
/// lines, code-fence markers, and short heading-only lines (titles), then joins what remains.
/// This is what the recall hook shows — for short rules the preview IS the delivered value, so
/// its quality directly drives injection usefulness (E6, 2026-07-05). The fallback ladder never
/// returns raw frontmatter: filtered body → post-frontmatter text.
pub(super) fn preview(content: &str, max: usize) -> String {
    let after_fm = strip_frontmatter(content);
    let body: Vec<&str> = after_fm
        .lines()
        .filter(|l| {
            let t = l.trim();
            if t.is_empty() || t.starts_with("<!--") || t.starts_with("```") {
                return false;
            }
            if t.starts_with('#') {
                // Heading: a short one is a title (drop); a long one carries content (keep).
                return t.trim_start_matches('#').trim().len() >= 40;
            }
            true
        })
        .collect();
    let joined = body.join(" ");
    let src = if joined.trim().is_empty() {
        after_fm
    } else {
        &joined
    };
    src.chars().take(max).collect()
}

pub(super) fn latest_analysis_path(
    directory: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    let mut reports = std::fs::read_dir(directory)
        .map_err(|error| format!("read analysis directory {}: {error}", directory.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|value| value.to_str()) == Some("json"))
        .collect::<Vec<_>>();
    reports.sort();
    reports
        .pop()
        .ok_or_else(|| format!("no analysis reports in {}", directory.display()))
}

pub(super) fn latest_analysis_json(
    directory: &std::path::Path,
) -> Result<serde_json::Value, String> {
    let latest = latest_analysis_path(directory)?;
    let raw = std::fs::read_to_string(&latest)
        .map_err(|error| format!("read analysis report {}: {error}", latest.display()))?;
    let report: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|error| format!("parse analysis report {}: {error}", latest.display()))?;
    let generated = report
        .get("generated_at")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            format!(
                "analysis stale: missing generated_at in {}",
                latest.display()
            )
        })?;
    let today = crate::time::now_iso();
    if generated.get(..10) != today.get(..10) {
        return Err(format!(
            "analysis stale: latest report {} is not from the current UTC date",
            latest.display()
        ));
    }
    Ok(report)
}

pub(super) fn analysis_response(directory: &std::path::Path) -> (u16, String) {
    match latest_analysis_json(directory) {
        Ok(report) => (200, report.to_string()),
        Err(error) => (
            503,
            serde_json::json!({ "error": "analysis unavailable", "detail": error }).to_string(),
        ),
    }
}

pub(super) fn configured_analysis_directory() -> std::path::PathBuf {
    crate::qa_env::daily_analysis_dir()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| configured_workspace_root().join("tools/.cache/metrics/daily-analysis"))
}

pub(super) fn configured_workspace_root() -> std::path::PathBuf {
    crate::qa_env::repo_root()
        .or_else(crate::qa_env::workspace_root)
        .map(std::path::PathBuf::from)
        .or_else(crate::paths::resident_workspace)
        .unwrap_or_else(crate::paths::state_root)
}

pub(super) fn anchor_retrieve_response(body: &str) -> (u16, String) {
    let value = match json_body(body) {
        Ok(value) => value,
        Err(response) => return response,
    };
    let Some(repo) = value
        .get("repo")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    else {
        return (400, json!({"error":"repo required"}).to_string());
    };
    let Some(anchor) = value
        .get("anchor")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    else {
        return (400, json!({"error":"anchor required"}).to_string());
    };
    // A relative anchor is local text; it is joined to the repo below.
    if ![repo, anchor]
        .into_iter()
        .all(crate::outside_path::accepted)
    {
        return (
            403,
            json!({"error":crate::outside_path::REFUSED}).to_string(),
        );
    }
    let max_bytes = match value.get("maxBytes") {
        None => DEFAULT_ANCHOR_RETRIEVE_BYTES,
        Some(value) => match value.as_u64().and_then(|value| usize::try_from(value).ok()) {
            Some(value) if value > 0 => value.min(MAX_ANCHOR_RETRIEVE_BYTES),
            _ => {
                return (
                    400,
                    json!({"error":"maxBytes must be a positive integer"}).to_string(),
                );
            }
        },
    };
    let workspace = match configured_workspace_root().canonicalize() {
        Ok(path) => path,
        Err(_) => {
            return (
                503,
                json!({"error":"workspace root unavailable"}).to_string(),
            );
        }
    };
    let repo = match std::path::Path::new(repo).canonicalize() {
        Ok(path) if path.starts_with(&workspace) => path,
        _ => {
            return (
                403,
                json!({"error":"repo is outside configured workspace"}).to_string(),
            );
        }
    };
    let requested = std::path::Path::new(anchor);
    let file = match (if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        repo.join(requested)
    })
    .canonicalize()
    {
        Ok(path) if path.starts_with(&repo) => path,
        _ => return (403, json!({"error":"anchor is outside repo"}).to_string()),
    };
    let metadata = match std::fs::metadata(&file) {
        Ok(metadata) if metadata.is_file() => metadata,
        _ => {
            return (
                400,
                json!({"error":"anchor must resolve to a regular file"}).to_string(),
            );
        }
    };
    let read_limit = max_bytes.saturating_add(4);
    let mut bytes = Vec::with_capacity(read_limit);
    let read_result = (|| -> std::io::Result<()> {
        use std::io::Read;
        std::fs::File::open(&file)?
            .take(read_limit as u64)
            .read_to_end(&mut bytes)?;
        Ok(())
    })();
    if read_result.is_err() {
        return (
            400,
            json!({"error":"anchor file could not be read"}).to_string(),
        );
    }
    let complete = metadata.len() <= read_limit as u64;
    let valid_end = match std::str::from_utf8(&bytes) {
        Ok(_) => bytes.len(),
        Err(error) if !complete && error.error_len().is_none() => error.valid_up_to(),
        Err(_) => {
            return (
                400,
                json!({"error":"anchor file must be valid UTF-8"}).to_string(),
            );
        }
    };
    let content_end = valid_end.min(max_bytes);
    let content_end = std::str::from_utf8(&bytes[..content_end])
        .map_or_else(|error| error.valid_up_to(), |_| content_end);
    let content = match std::str::from_utf8(&bytes[..content_end]) {
        Ok(content) => content,
        Err(_) => {
            return (
                400,
                json!({"error":"anchor file must be valid UTF-8"}).to_string(),
            );
        }
    };
    let truncated = metadata.len() > content_end as u64;
    (
        200,
        json!({
            "path": file.strip_prefix(&repo).unwrap_or(&file).to_string_lossy(),
            "sha256": sha256_bytes(content.as_bytes()),
            "content": content,
            "truncated": truncated,
        })
        .to_string(),
    )
}

/// Shared `/freshness` response assembly for the resident and the test-routed dispatcher.
/// F19 fix: `sessionId` and `worktreePath` are the caller's
/// declared identity on the source-barrier receipt. Silently defaulting either one
/// (`"freshness-http"` / the raw `repoRoot`) let every caller that omitted its identity collapse
/// onto the same receipt identity, which defeats the receipt's purpose — both are now required,
/// with no fallback value invented on the caller's behalf.
pub(super) fn freshness_response_body(
    v: &Value,
    verdict: &crate::freshness::FreshnessVerdict,
    repo_root: &std::path::Path,
) -> (u16, String) {
    let Some(session_id) = v
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return (
            400,
            serde_json::json!({ "error": "sessionId required" }).to_string(),
        );
    };
    let Some(worktree_path) = v
        .get("worktreePath")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return (
            400,
            serde_json::json!({ "error": "worktreePath required" }).to_string(),
        );
    };
    let requested_worktree = match crate::freshness::canonical_repo_root(
        std::path::Path::new(worktree_path),
        &configured_workspace_root(),
    ) {
        Ok(root) => root,
        Err(_) => {
            return (
                400,
                serde_json::json!({ "error": "worktreePath invalid" }).to_string(),
            );
        }
    };
    if requested_worktree != repo_root {
        return (
            409,
            serde_json::json!({ "error": "worktreePath does not match repoRoot" }).to_string(),
        );
    }
    let repository_id = v
        .get("repositoryId")
        .and_then(Value::as_str)
        .unwrap_or("workspace-root");
    let mut payload_value = match serde_json::to_value(verdict) {
        Ok(value) => value,
        Err(_) => {
            return (
                500,
                serde_json::json!({ "error": "freshness serialization failed" }).to_string(),
            );
        }
    };
    payload_value["sourceBarrierReceipt"] = crate::freshness::source_barrier_receipt(
        verdict,
        repository_id,
        session_id,
        &repo_root.to_string_lossy(),
    );
    match serde_json::to_string(&payload_value) {
        Ok(payload) => (200, payload),
        Err(_) => (
            500,
            serde_json::json!({ "error": "freshness serialization failed" }).to_string(),
        ),
    }
}

pub(super) fn observable_query_response(
    store: &MemoryStore,
    body: &str,
    route: ObservableQueryRoute,
) -> (u16, String) {
    let Ok(request) = serde_json::from_str::<Value>(body) else {
        return (
            400,
            serde_json::json!({ "error": "invalid observable event query" }).to_string(),
        );
    };
    // `limit` is required with no default: a caller that omits it would otherwise silently receive
    // whatever bound we picked and read a partial ledger as though it were the whole one.
    let Some(limit) = request.get("limit").and_then(Value::as_u64) else {
        return (
            400,
            serde_json::json!({ "error": "limit required" }).to_string(),
        );
    };
    let text = |key: &str| {
        request
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    let filter = crate::context_telemetry::ObservableEventQuery {
        since: text("since"),
        until: text("until"),
        event_type: text("eventType"),
        session_id: text("sessionId"),
        task_id: text("taskId"),
        trace_id: text("traceId"),
        installation_id: text("installationId"),
        after_sequence: request.get("afterSequence").and_then(Value::as_i64),
        limit: limit as usize,
    };
    let queried = match route {
        ObservableQueryRoute::Taste => store.db().query_observable_events_for_taste(&filter),
        ObservableQueryRoute::Insights => store.db().query_observable_events_for_insights(&filter),
        ObservableQueryRoute::ForgeTimeAccounting => {
            store.db().query_observable_events_for_forge(&filter)
        }
    };
    match queried {
        Ok(result) => match serde_json::to_string(&result) {
            Ok(payload) => (200, payload),
            Err(_) => (
                500,
                serde_json::json!({ "error": "observable query serialization failed" }).to_string(),
            ),
        },
        Err(crate::context_telemetry::ContextTelemetryError::Invalid(error)) => {
            (400, serde_json::json!({ "error": error }).to_string())
        }
        Err(_) => (
            500,
            serde_json::json!({ "error": "observable event storage unavailable" }).to_string(),
        ),
    }
}

pub(super) fn route_path(url: &str) -> &str {
    url.split('?').next().unwrap_or(url)
}

pub(super) fn remember_failure(error: String) -> (u16, String) {
    if error.starts_with("memory_secret_refused") {
        return (
            400,
            serde_json::json!({"code": "memory_secret_refused", "error": error}).to_string(),
        );
    }
    (500, serde_json::json!({ "error": error }).to_string())
}

pub(super) fn json_body(body: &str) -> Result<serde_json::Value, (u16, String)> {
    if body.trim().is_empty() {
        return Err((400, "{\"error\":\"empty json body\"}".to_string()));
    }
    serde_json::from_str(body).map_err(|_| (400, "{\"error\":\"malformed json body\"}".to_string()))
}

pub(super) fn lifecycle_input_from_json(value: &Value) -> Result<MemoryLifecycleInputV1, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "request body must be an object".to_string())?;
    let lifecycle = [
        "effectiveFromMs",
        "effectiveUntilMs",
        "expiresAtMs",
        "reviewAfterMs",
        "priorityClass",
        "confidence",
        "confidenceBasis",
        "supersedes",
        "authority",
        "influenceClass",
    ]
    .into_iter()
    .filter_map(|key| {
        object
            .get(key)
            .map(|value| (key.to_string(), value.clone()))
    })
    .collect::<serde_json::Map<_, _>>();
    serde_json::from_value(Value::Object(lifecycle))
        .map_err(|error| format!("invalid lifecycle input: {error}"))
}

pub(super) fn public_write_guard_defaults(lifecycle: &mut MemoryLifecycleInputV1) {
    if lifecycle.authority.is_none() {
        lifecycle.authority = Some("A0".into());
    }
    if lifecycle.influence_class.is_none() {
        lifecycle.influence_class = Some("data_only".into());
    }
}

pub(super) fn event_context(v: &serde_json::Value, fallback_surface: &str) -> MemoryEventContext {
    let surface = v
        .get("client")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(fallback_surface);
    let mut context = MemoryEventContext::new(surface);
    if let Some(session) = v.get("session").and_then(|value| value.as_str()) {
        context = context.with_session(session);
    }
    if let Some(turn_id) = v
        .get("turn_id")
        .or_else(|| v.get("decision_id"))
        .and_then(|value| value.as_str())
    {
        context = context.with_turn(turn_id);
    }
    if let Some(trace_id) = v.get("trace_id").and_then(|value| value.as_str()) {
        context = context.with_trace(trace_id);
    }
    context
}

pub(super) fn best_effort_event_context(body: &str, fallback_surface: &str) -> MemoryEventContext {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .map(|value| event_context(&value, fallback_surface))
        .unwrap_or_else(|| MemoryEventContext::new(fallback_surface))
}

pub(super) fn external_route_stage(path: &str) -> Option<(&'static str, ExternalLifecycleStage)> {
    match path {
        "/put" | "/v1/memories:batch" => Some(("write", ExternalLifecycleStage::Validation)),
        "/delete" => Some(("delete", ExternalLifecycleStage::Validation)),
        "/get" | "/list" => Some(("read", ExternalLifecycleStage::Provider)),
        _ => None,
    }
}

pub(super) fn record_http_rejection(
    store: &MemoryStore,
    path: &str,
    status: &str,
    reason_code: &str,
) -> Result<(), String> {
    let Some((operation, stage)) = external_route_stage(path) else {
        return Ok(());
    };
    store.record_external_lifecycle(
        &MemoryEventContext::new("http"),
        operation,
        crate::store::ExternalOutcome {
            stage,
            status,
            reason_code,
        },
        crate::store::ExternalRecord {
            memory_id: None,
            scope_id: None,
            artifact_family: "memory",
            producer: "http",
        },
        1,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn record_external_or_500(
    store: &MemoryStore,
    context: &MemoryEventContext,
    operation: &str,
    stage: ExternalLifecycleStage,
    status: &str,
    reason_code: &str,
    memory_id: Option<&str>,
    scope_id: Option<&str>,
    artifact_family: &str,
    producer: &str,
    quantity: usize,
) -> Option<(u16, String)> {
    store
        .record_external_lifecycle(
            context,
            operation,
            crate::store::ExternalOutcome {
                stage,
                status,
                reason_code,
            },
            crate::store::ExternalRecord {
                memory_id,
                scope_id,
                artifact_family,
                producer,
            },
            quantity,
        )
        .err()
        .map(|_| {
            (
                500,
                serde_json::json!({ "error": "external lifecycle accounting unavailable" })
                    .to_string(),
            )
        })
}

pub(super) fn observation_catalog() -> Option<crate::catalog::ContextCatalog> {
    let path = match RESIDENT_CATALOG_PATH.get() {
        Some(path) => path.clone(),
        None => crate::catalog::default_catalog_path().ok()?,
    };
    crate::catalog::ContextCatalog::open(path).ok()
}

pub(super) fn route(store: &MemoryStore, method: &str, url: &str, body: &str) -> (u16, String) {
    let catalog = if route_path(url) == crate::adapt_service::OBSERVATION_PATH {
        observation_catalog()
    } else {
        None
    };
    route_with_context_ingest_lease(store, catalog.as_ref(), None, method, url, body, None)
}

/// Closed SDK operation selection delegates to the same canonical handlers as HTTP.
pub(crate) fn explicit_memory_response(
    store: &MemoryStore,
    operation: rightkit_context_protocol::explicit::ExplicitOperation,
    request: &serde_json::Map<String, Value>,
) -> (u16, Value) {
    use rightkit_context_protocol::explicit::ExplicitOperation as Op;
    if operation == Op::AdaptCompare {
        let request: rightkit_adapt::comparison::CandidateComparisonV1 =
            match serde_json::from_value(Value::Object(request.clone())) {
                Ok(value) => value,
                Err(error) => {
                    return (
                        400,
                        json!({"code":"invalid_request","error":format!("invalid ADP-076 comparison: {error}")}),
                    );
                }
            };
        let decision = match rightkit_adapt::comparison::compare(&request) {
            Ok(value) => value,
            Err(error) => return (400, json!({"code":"invalid_request","error":error})),
        };
        let decision_value = match serde_json::to_value(&decision) {
            Ok(value) => value,
            Err(error) => {
                return (
                    500,
                    json!({"code":"internal_error","error":error.to_string()}),
                );
            }
        };
        let receipt = match crate::adapt_service::journal(
            store,
            &request.scope,
            "adapt.comparison",
            &request.comparison_id,
            decision_value.clone(),
        ) {
            Ok(value) => value,
            Err(error) => return (500, json!({"code":"store_error","error":error})),
        };
        return (200, json!({"decision":decision_value,"receipt":receipt}));
    }
    if operation == Op::ActivityRead {
        let limit = request
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(20)
            .min(10_000) as usize;
        return (200, store.activity_json(limit));
    }
    let (method, path) = match operation {
        Op::Activity => ("POST", "/activity"),
        Op::Delete => ("POST", "/delete"),
        Op::Federate => ("POST", "/federate"),
        Op::Get => ("POST", "/get"),
        Op::List => ("POST", "/list"),
        Op::Metrics => ("GET", "/metrics"),
        Op::Put => ("POST", "/put"),
        Op::Recall => ("POST", "/recall"),
        Op::Remember => ("POST", "/remember"),
        Op::RememberConsolidated => ("POST", "/remember_consolidated"),
        Op::Scopes => ("POST", "/scopes"),
        Op::Search => ("POST", "/search"),
        Op::Use => ("POST", "/use"),
        _ => {
            return (
                400,
                json!({"code":"invalid_request","error":"unsupported memory operation"}),
            );
        }
    };
    let (status, body) = route(
        store,
        method,
        path,
        &Value::Object(request.clone()).to_string(),
    );
    match serde_json::from_str(&body) {
        Ok(value) => (status, value),
        Err(_) => (
            500,
            json!({"code":"commit_unknown","error":"owner response serialization failed"}),
        ),
    }
}

pub(super) fn claims_reserved_adapt_authority(item: &crate::store::MemoryBatchItem) -> bool {
    item.artifact_family == "adapt"
        || item.producer == "adapt_native"
        || item.record_type == "taste_preference"
        || item.client == "membrane_adapt"
        || (item.lifecycle.authority.as_deref() == Some("A2")
            && item.lifecycle.influence_class.as_deref() == Some("behavioral_directive"))
}

/// Production federation route is native and same-process. Its request-time
/// H8 ceiling is validated before fan-out and its Push selection is attached
/// to the same response.
pub(super) fn federate_route_response(store: &MemoryStore, body: &str) -> (u16, String) {
    crate::pull::federation::native_route_response_with_store(body, Some(store))
}

pub(super) fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn observation_body_response(store: &MemoryStore, body: &str) -> (u16, String) {
    let catalog = observation_catalog();
    observation_response_and_publish(store, catalog.as_ref(), body)
}

pub(super) fn observation_response_and_publish(
    store: &MemoryStore,
    catalog: Option<&ContextCatalog>,
    body: &str,
) -> (u16, String) {
    use std::sync::atomic::Ordering;
    OBSERVATION_WINDOWS_IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
    // Session-transcript append/forget is a typed operation on this same
    // route: it gets 200/409/410 semantics rather than the generic 400
    // collapse, and it never produces an observation window for the
    // background-review publisher.
    let response = match crate::adapt_observations::transcript_response(store, body) {
        Some(transcript) => transcript,
        None => crate::adapt_observations::response_with_catalog(store, catalog, body),
    };
    let concurrent = OBSERVATION_WINDOWS_IN_FLIGHT
        .fetch_sub(1, Ordering::SeqCst)
        .saturating_sub(1);
    if response.0 == 200 {
        publish_background_review_input(store, body, concurrent > 0);
    }
    response
}

pub(super) fn publish_background_review_input(
    store: &MemoryStore,
    body: &str,
    foreground_active: bool,
) {
    let Ok(crate::adapt_observations::AdaptObservationRequestV1::Analyze {
        scope,
        window_id,
        session_id,
        task_id,
        ..
    }) = serde_json::from_str::<crate::adapt_observations::AdaptObservationRequestV1>(body)
    else {
        // Acknowledge/Outcome operations append no session window.
        return;
    };
    let root = configured_workspace_root();
    match crate::background_review_input::publish_observation_window(
        store,
        &root,
        &scope,
        &session_id,
        &task_id,
        &window_id,
        foreground_active,
        crate::time::now_millis() as u64,
    ) {
        Ok(Some(window)) => stderr_line!(
            "membrane background-review-input published session={} seq={}..={}",
            window.session_id,
            window.from_seq,
            window.to_seq
        ),
        Ok(None) => {}
        Err(error) => {
            stderr_line!("membrane background-review-input refused: {error}")
        }
    }
}
