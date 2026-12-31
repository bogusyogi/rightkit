//! HTTP bindings for the per-client filesystem watcher.

use axum::{
    extract::{Path as AxumPath, State},
    http::StatusCode,
    response::Json,
    routing::{delete, get, post},
    Router,
};
pub use rightkit_agent_server_services::watch::*;
use rightkit_agent_server_state::fs_watch_ctx::FsWatchCtx;

pub fn router() -> Router<FsWatchCtx> {
    Router::new()
        .route("/fs/watch/{client_id}", post(watch_handler))
        .route("/fs/watch/{client_id}/{watch_id}", delete(unwatch_handler))
        .route("/fs/watch/{client_id}/{watch_id}/poll", get(poll_handler))
}

async fn watch_handler(
    State(ctx): State<FsWatchCtx>,
    AxumPath(client_id): AxumPath<String>,
    Json(req): Json<FsWatchRequest>,
) -> Result<Json<FsWatchResponse>, (StatusCode, Json<FsWatchError>)> {
    ctx.fs_watch
        .watch(client_id, req)
        .await
        .map(Json)
        .map_err(|err| (StatusCode::CONFLICT, Json(err)))
}

async fn unwatch_handler(
    State(ctx): State<FsWatchCtx>,
    AxumPath((client_id, watch_id)): AxumPath<(String, String)>,
) -> Json<FsUnwatchResponse> {
    let result = ctx
        .fs_watch
        .unwatch(client_id, watch_id)
        .await
        .unwrap_or(FsUnwatchResponse {});
    Json(result)
}

async fn poll_handler(
    State(ctx): State<FsWatchCtx>,
    AxumPath((client_id, watch_id)): AxumPath<(String, String)>,
) -> Json<FsWatchPollResponse> {
    Json(ctx.fs_watch.poll(client_id, watch_id).await)
}
