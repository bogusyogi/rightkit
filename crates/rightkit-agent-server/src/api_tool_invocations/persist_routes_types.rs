use super::*;

pub(crate) fn tool_invocation_routes() -> Router<DaemonState> {
    Router::new()
        .route(
            "/sessions/{id}/tool-invocations",
            get(list_session_tool_invocations_handler),
        )
        .route("/tool-invocations/{id}", get(get_tool_invocation_handler))
        .route(
            "/tool-invocations/{id}/cancel",
            post(cancel_tool_invocation_handler),
        )
        .route(
            "/tool-invocations/{id}/events",
            get(get_tool_invocation_events_handler),
        )
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CancelToolInvocationResponse {
    pub(super) cancelled: bool,
    pub(super) tool_invocation_id: String,
    pub(super) session_id: String,
    pub(super) reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CancelToolInvocationBody {
    #[serde(default)]
    pub(super) reason: Option<String>,
}
