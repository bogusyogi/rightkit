// Adapt routes. Membrane is a CLI consumer's dependency (context contract rule 39): every route
// is one bounded `membrane adapt ...` call and answers a typed error without Membrane. `insights`
// is the route every host has: the `insights` command and the TUI call it. The other six
// (`status`, `review-taste`, `adjudicate-taste`, `apply-insights`, `apply-taste`, `recall`) are
// mounted only on a host whose `adapt_routes` option is on; the routes that name a file read it
// only from inside a workspace the engine knows (`workspaceRoot`).

use super::*;

pub(super) fn default_adapt_scope() -> String {
    "global".into()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReviewTasteBody {
    /// A file inside `workspace_root`, as a path relative to it.
    pub(super) input: std::path::PathBuf,
    /// The workspace the file is in; it must be one the engine knows.
    pub(super) workspace_root: Option<String>,
    pub(super) installation_id: String,
    pub(super) canonical_pool_sha256: Option<String>,
    pub(super) created_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AdjudicateTasteBody {
    /// A file inside `workspace_root`, as a path relative to it (or `manifest_value` inline).
    pub(super) manifest: Option<std::path::PathBuf>,
    /// The workspace `manifest` and `decisions` are in; it must be one the engine knows.
    pub(super) workspace_root: Option<String>,
    pub(super) manifest_value: Option<Value>,
    pub(super) decisions: std::path::PathBuf,
    pub(super) validated_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ApplyInsightsBody {
    /// A file inside `workspace_root`, as a path relative to it.
    pub(super) input: std::path::PathBuf,
    /// The workspace the file is in; it must be one the engine knows.
    pub(super) workspace_root: Option<String>,
    pub(super) installation_id: String,
    #[serde(default)]
    pub(super) dry_run: bool,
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
pub(super) struct ApplyTasteBody {
    /// A file inside `workspace_root`, as a path relative to it (or `manifest_value` inline).
    pub(super) manifest: Option<std::path::PathBuf>,
    /// The workspace `manifest` is in; it must be one the engine knows.
    pub(super) workspace_root: Option<String>,
    pub(super) manifest_value: Option<Value>,
    #[serde(default)]
    pub(super) dry_run: bool,
}

pub(super) enum ManifestInput {
    Path(std::path::PathBuf),
    Inline(Value),
}

pub(super) fn manifest_input(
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

pub(super) fn with_manifest_path<T>(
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
pub(super) struct RecallBody {
    pub(super) query: String,
    #[serde(default = "default_recall_k")]
    pub(super) k: usize,
    #[serde(default = "default_adapt_scope")]
    pub(super) scope: String,
    #[serde(default)]
    pub(super) dimensions: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct AdaptStatusQuery {
    #[serde(default = "default_adapt_scope")]
    pub(super) scope: String,
}

pub(super) async fn get_adapt_status(
    State(state): State<DaemonState>,
    axum::extract::Query(query): axum::extract::Query<AdaptStatusQuery>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    run_adapt(&state, move |backend| backend.adapt_status(&query.scope)).await
}

pub(super) async fn post_adapt_review_taste(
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

pub(super) async fn post_adapt_adjudicate_taste(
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

pub(super) async fn post_adapt_apply_insights(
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

pub(super) async fn post_adapt_apply_taste(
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

pub(super) async fn post_adapt_recall(
    State(state): State<DaemonState>,
    Json(body): Json<RecallBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    run_adapt(&state, move |backend| {
        backend.adapt_recall(&body.query, body.k, &body.scope, &body.dimensions)
    })
    .await
}

/// Run one bounded Membrane CLI call off the async runtime (the adapter enforces its timeout).
pub(super) async fn run_adapt<F>(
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

pub(super) fn default_recall_k() -> usize {
    6
}
pub(super) fn default_min_recurrence() -> u32 {
    2
}

pub(super) fn adapt_unavailable() -> (axum::http::StatusCode, Json<Value>) {
    (
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        Json(serde_json::json!({
            "schemaVersion": crate::host_identity::schema("context-adapt.v1"),
            "error": "adapt_unavailable",
            "reason": rightkit_memory_client::membrane::OFF_REASON
        })),
    )
}

pub(super) fn adapt_error(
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
pub(super) fn confine_adapt_file(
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

pub(super) fn adapt_bad_request(message: String) -> (axum::http::StatusCode, Json<Value>) {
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
