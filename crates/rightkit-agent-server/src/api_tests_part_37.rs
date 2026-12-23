/// The loopback Membrane context route is gone after the CLI cutover.
#[tokio::test]
async fn removed_membrane_context_route_stays_absent() {
    crate::scratch_state::use_scratch_state();
    let app = build_router(DaemonState::new(""));
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/runtime/membrane/context")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "body": {},
                        "identity": {
                            "sessionId": "session-h8",
                            "taskId": "task-h8",
                            "requestId": "request-h8",
                            "generation": "generation-h8"
                        },
                        "capacity": {
                            "contextWindowTokens": 1024,
                            "reservedTokens": 128,
                            "observedContextTokens": 256,
                            "estimatorBasis": {"id": "test", "version": "v1"}
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    // The Membrane CLI cutover (6cb6a726d) removed the loopback
    // `/runtime/membrane/context` route; context now comes from Pulse's CLI.
    assert_eq!(resp.status(), axum::http::StatusCode::NOT_FOUND);
}

/// Sanity-check that the router still answers a session route, so the negative
/// assertion above is not a false positive from a misconfigured test router.
#[tokio::test]
async fn sessions_route_still_responds_to_a_real_endpoint() {
    crate::scratch_state::use_scratch_state();
    let app = build_router(DaemonState::new(""));
    let resp = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/sessions")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    // 200 (empty list) or 5xx (storage not initialised) is fine; the point
    // is that `/sessions` is registered.
    let status = resp.status();
    assert!(
        status == axum::http::StatusCode::OK || status.is_server_error(),
        "GET /sessions should be routed (got {status})"
    );
}

/// The Files panel depends on `/workspace/tree`. Keeping the implementation
/// module compiled is insufficient: the production router must mount it.
#[tokio::test]
async fn workspace_tree_route_is_mounted_on_the_running_router() {
    crate::scratch_state::use_scratch_state();
    let app = build_router(DaemonState::new(""));
    let resp = app
        .oneshot(
            Request::builder()
                .method("GET")
                // Deliberately omit the required workspaceRoot query. A
                // mounted handler returns 400; a missing router merge is 404.
                .uri("/workspace/tree")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        axum::http::StatusCode::BAD_REQUEST,
        "/workspace/tree must be mounted on the production router"
    );
}

/// Root listing is the Files panel's first real request. Merely proving
/// the route exists misses the empty-path contract used by the frontend.
#[tokio::test]
async fn workspace_tree_lists_the_selected_workspace_root() {
    crate::scratch_state::use_scratch_state();
    let root = unique_temp_dir("router-root");
    std::fs::write(root.join("visible.txt"), "visible").unwrap();

    let app = build_router(DaemonState::new(""));
    let uri = format!(
        "/workspace/tree?workspaceRoot={}&path=",
        encode_query_value(&root.to_string_lossy())
    );
    let resp = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let _ = std::fs::remove_dir_all(root);
    assert_eq!(
        resp.status(),
        axum::http::StatusCode::OK,
        "the Files panel must be able to list an empty relative root path"
    );
}
