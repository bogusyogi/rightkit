// Adapt routes. Membrane is a CLI consumer's dependency (context contract rule 39): every route
// is one bounded `membrane adapt ...` call and answers a typed error without Membrane. `insights`
// is the route every host has: the `insights` command and the TUI call it. The other six
// (`status`, `review-taste`, `adjudicate-taste`, `apply-insights`, `apply-taste`, `recall`) are
// mounted only on a host whose `adapt_routes` option is on; the routes that name a file read it
// only from inside a workspace the engine knows (`workspaceRoot`).
use std::io::Write as _;

fn default_adapt_scope() -> String {
    "global".into()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewTasteBody {
    /// A file inside `workspace_root`, as a path relative to it.
    input: std::path::PathBuf,
    /// The workspace the file is in; it must be one the engine knows.
    workspace_root: Option<String>,
    installation_id: String,
    canonical_pool_sha256: Option<String>,
    created_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AdjudicateTasteBody {
    /// A file inside `workspace_root`, as a path relative to it (or `manifest_value` inline).
    manifest: Option<std::path::PathBuf>,
    /// The workspace `manifest` and `decisions` are in; it must be one the engine knows.
    workspace_root: Option<String>,
    manifest_value: Option<Value>,
    decisions: std::path::PathBuf,
    validated_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApplyInsightsBody {
    /// A file inside `workspace_root`, as a path relative to it.
    input: std::path::PathBuf,
    /// The workspace the file is in; it must be one the engine knows.
    workspace_root: Option<String>,
    installation_id: String,
    #[serde(default)]
    dry_run: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct InsightsBody {
    #[serde(default)]
    pub(crate) session_ids: Vec<String>,
    /// Sent by clients; `membrane adapt mine-session` takes no workspace, so only `scope` narrows
    /// the mining.
    #[serde(default)]
    pub(crate) workspace_root: Option<String>,
    #[serde(default = "default_adapt_scope")]
    pub(crate) scope: String,
    #[serde(default = "default_min_recurrence")]
    pub(crate) min_recurrence: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApplyTasteBody {
    /// A file inside `workspace_root`, as a path relative to it (or `manifest_value` inline).
    manifest: Option<std::path::PathBuf>,
    /// The workspace `manifest` is in; it must be one the engine knows.
    workspace_root: Option<String>,
    manifest_value: Option<Value>,
    #[serde(default)]
    dry_run: bool,
}

enum ManifestInput {
    Path(std::path::PathBuf),
    Inline(Value),
}

fn manifest_input(
    path: Option<std::path::PathBuf>,
    value: Option<Value>,
) -> Result<ManifestInput, String> {
    match (path, value) {
        (Some(_), Some(_)) => Err("provide exactly one of manifest or manifestValue".into()),
        (None, None) => Err("one of manifest or manifestValue is required".into()),
        (Some(path), None) => Ok(ManifestInput::Path(path)),
        (None, Some(value)) => Ok(ManifestInput::Inline(value)),
    }
}

fn with_manifest_path<T>(
    input: ManifestInput,
    call: impl FnOnce(std::path::PathBuf) -> Result<T, rightkit_memory_client::membrane::MembraneError>,
) -> Result<T, rightkit_memory_client::membrane::MembraneError> {
    match input {
        ManifestInput::Path(path) => call(path),
        ManifestInput::Inline(value) => {
            let mut file = tempfile::NamedTempFile::new().map_err(|error| {
                rightkit_memory_client::membrane::MembraneError::Spawn(format!(
                    "create temporary Adapt manifest: {error}"
                ))
            })?;
            serde_json::to_writer(&mut file, &value).map_err(|error| {
                rightkit_memory_client::membrane::MembraneError::Parse(format!(
                    "serialize inline Adapt manifest: {error}"
                ))
            })?;
            file.flush().map_err(|error| {
                rightkit_memory_client::membrane::MembraneError::Spawn(format!(
                    "flush temporary Adapt manifest: {error}"
                ))
            })?;
            call(file.path().to_path_buf())
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecallBody {
    query: String,
    #[serde(default = "default_recall_k")]
    k: usize,
    #[serde(default = "default_adapt_scope")]
    scope: String,
    #[serde(default)]
    dimensions: Vec<String>,
}

#[derive(Deserialize)]
struct AdaptStatusQuery {
    #[serde(default = "default_adapt_scope")]
    scope: String,
}

async fn get_adapt_status(
    State(state): State<DaemonState>,
    axum::extract::Query(query): axum::extract::Query<AdaptStatusQuery>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    run_adapt(&state, move |backend| backend.adapt_status(&query.scope)).await
}

async fn post_adapt_review_taste(
    State(state): State<DaemonState>,
    Json(body): Json<ReviewTasteBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let input = confine_adapt_file(body.workspace_root.as_deref(), &body.input)?;
    run_adapt(&state, move |backend| {
        backend.adapt_taste_review(
            &input,
            &body.installation_id,
            &body.created_at,
            body.canonical_pool_sha256.as_deref(),
        )
    })
    .await
}

async fn post_adapt_adjudicate_taste(
    State(state): State<DaemonState>,
    Json(body): Json<AdjudicateTasteBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let manifest = manifest_input(body.manifest, body.manifest_value).map_err(adapt_bad_request)?;
    let manifest = match manifest {
        ManifestInput::Path(path) => {
            ManifestInput::Path(confine_adapt_file(body.workspace_root.as_deref(), &path)?)
        }
        inline @ ManifestInput::Inline(_) => inline,
    };
    let decisions = confine_adapt_file(body.workspace_root.as_deref(), &body.decisions)?;
    run_adapt(&state, move |backend| {
        with_manifest_path(manifest, |path| {
            backend.adapt_adjudicate_taste(&path, &decisions, &body.validated_at)
        })
    })
    .await
}

async fn post_adapt_apply_insights(
    State(state): State<DaemonState>,
    Json(body): Json<ApplyInsightsBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let input = confine_adapt_file(body.workspace_root.as_deref(), &body.input)?;
    run_adapt(&state, move |backend| {
        backend.adapt_apply_insights(&input, &body.installation_id, body.dry_run)
    })
    .await
}

/// Mine committed sessions for insights (report only). Bounds are checked first, so a caller gets
/// a request error before any availability error.
pub(crate) async fn post_adapt_insights(
    State(state): State<DaemonState>,
    Json(body): Json<InsightsBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    if body.session_ids.len() > 128
        || body.session_ids.iter().any(|id| id.trim().is_empty())
        || body.scope.trim().is_empty()
        || !(1..=100).contains(&body.min_recurrence)
    {
        return Err(adapt_bad_request("invalid Insights mining bounds".into()));
    }
    tracing::debug!(
        sessions = body.session_ids.len(),
        workspace_scoped = body.workspace_root.is_some(),
        "Insights mining requested"
    );
    run_adapt(&state, move |backend| {
        backend.adapt_mine_session(&body.session_ids, &body.scope, body.min_recurrence)
    })
    .await
}

async fn post_adapt_apply_taste(
    State(state): State<DaemonState>,
    Json(body): Json<ApplyTasteBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let manifest = manifest_input(body.manifest, body.manifest_value).map_err(adapt_bad_request)?;
    let manifest = match manifest {
        ManifestInput::Path(path) => {
            ManifestInput::Path(confine_adapt_file(body.workspace_root.as_deref(), &path)?)
        }
        inline @ ManifestInput::Inline(_) => inline,
    };
    run_adapt(&state, move |backend| {
        with_manifest_path(manifest, |path| {
            backend.adapt_apply_manifest(&path, body.dry_run)
        })
    })
    .await
}

async fn post_adapt_recall(
    State(state): State<DaemonState>,
    Json(body): Json<RecallBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    run_adapt(&state, move |backend| {
        backend.adapt_recall(&body.query, body.k, &body.scope, &body.dimensions)
    })
    .await
}

/// Run one bounded Membrane CLI call off the async runtime (the adapter enforces its timeout).
async fn run_adapt<F>(
    state: &DaemonState,
    call: F,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)>
where
    F: FnOnce(
            &dyn rightkit_memory_client::membrane::MembraneBackend,
        ) -> Result<Value, rightkit_memory_client::membrane::MembraneError>
        + Send
        + 'static,
{
    let backend = state.membrane.clone();
    tokio::task::spawn_blocking(move || call(&*backend))
        .await
        .map_err(|_| adapt_unavailable())?
        .map(Json)
        .map_err(adapt_error)
}

fn default_recall_k() -> usize {
    6
}
fn default_min_recurrence() -> u32 {
    2
}

fn adapt_unavailable() -> (axum::http::StatusCode, Json<Value>) {
    (
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        Json(serde_json::json!({
            "schemaVersion": crate::host_identity::schema("context-adapt.v1"),
            "error": "adapt_unavailable",
            "reason": rightkit_memory_client::membrane::OFF_REASON
        })),
    )
}

fn adapt_error(
    error: rightkit_memory_client::membrane::MembraneError,
) -> (axum::http::StatusCode, Json<Value>) {
    use rightkit_memory_client::membrane::MembraneError;
    if matches!(error, MembraneError::Unavailable(_)) {
        return adapt_unavailable();
    }
    let status = match error {
        MembraneError::Usage(_) => axum::http::StatusCode::BAD_REQUEST,
        MembraneError::Timeout(_) => axum::http::StatusCode::GATEWAY_TIMEOUT,
        _ => axum::http::StatusCode::BAD_GATEWAY,
    };
    (
        status,
        Json(serde_json::json!({
            "schemaVersion": crate::host_identity::schema("context-adapt.v1"),
            "error": "adapt_operation_failed",
            "detail": error.to_string()
        })),
    )
}

/// A file a client names, read only from inside a workspace the engine knows: `workspaceRoot` is
/// required, the path is relative to it, and the policy of every workspace read applies (no `..`,
/// no symlink out, no secret file name, no read-deny glob).
fn confine_adapt_file(
    workspace_root: Option<&str>,
    path: &std::path::Path,
) -> Result<std::path::PathBuf, (axum::http::StatusCode, Json<Value>)> {
    let Some(root) = workspace_root
        .map(str::trim)
        .filter(|root| !root.is_empty())
    else {
        return Err(adapt_bad_request(
            "workspaceRoot is required with a file path".into(),
        ));
    };
    let Some(relative) = path.to_str() else {
        return Err(adapt_bad_request("the file path is not valid text".into()));
    };
    crate::api_workspace::resolve_workspace_file(root, relative).map_err(|(status, reason)| {
        (
            status,
            Json(serde_json::json!({
                "schemaVersion": crate::host_identity::schema("context-adapt.v1"),
                "error": "adapt_path_refused",
                "reason": reason,
            })),
        )
    })
}

fn adapt_bad_request(message: String) -> (axum::http::StatusCode, Json<Value>) {
    (
        axum::http::StatusCode::BAD_REQUEST,
        Json(serde_json::json!({
            "schemaVersion": crate::host_identity::schema("context-adapt.v1"),
            "error": "invalid_adapt_request",
            "reason": message,
        })),
    )
}

#[cfg(test)]
mod adapt_route_tests {
    use super::*;

    #[tokio::test]
    async fn adjudication_reads_its_files_only_from_inside_a_named_workspace() {
        let body: AdjudicateTasteBody = serde_json::from_value(serde_json::json!({
            "manifestValue": {},
            "decisions": "decisions.json",
            "validatedAt": "2026-01-01T00:00:00Z",
        }))
        .expect("body");
        let (status, Json(error)) =
            post_adapt_adjudicate_taste(State(crate::scratch_state::scratch_daemon()), Json(body))
                .await
                .expect_err("refused before Membrane is called");
        assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
        assert_eq!(error["error"], "invalid_adapt_request");
    }
}

#[cfg(test)]
mod adapt_contract_tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    #[test]
    fn manifest_input_requires_exactly_one_source() {
        assert!(manifest_input(None, None).is_err());
        assert!(manifest_input(Some("manifest.json".into()), Some(Value::Null)).is_err());
        assert!(matches!(
            manifest_input(None, Some(serde_json::json!({"manifest": true}))),
            Ok(ManifestInput::Inline(_))
        ));
    }

    #[tokio::test]
    async fn adapt_status_requires_daemon_authentication() {
        crate::scratch_state::use_scratch_state();
        let app = crate::api::build_router(DaemonState::new("adapt-token"));
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/runtime/context/adapt/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn adapt_status_reports_unavailable_without_membrane() {
        crate::scratch_state::use_scratch_state();
        let app = crate::api::build_router(DaemonState::new("adapt-token"));
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/runtime/context/adapt/status")
                    .header("authorization", "Bearer adapt-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            axum::http::StatusCode::SERVICE_UNAVAILABLE
        );
    }
}
