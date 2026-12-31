//! The execution handlers' replies against the contract's response schemas (rightkit#2238,
//! orthic#36 proposal 115).

use super::schema_checks;
use crate::api::lock_recover;
use crate::api_execution::execution_routes;
use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
};
use serde_json::Value;
use tower::ServiceExt;

#[tokio::test]
async fn create_workspace_reply_matches_its_contract_schema() {
    let root = std::env::temp_dir().join(format!(
        "rk-2238-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default()
    ));
    std::fs::create_dir_all(&root).expect("temporary workspace root");
    // The daemon's process authority, as host composition installs it (see daemon_state's tests).
    let _ =
        rightkit_agent_coding_tools::process_resource_authority::install_process_resource_profile(
            rightkit_agent_coding_tools::process_resource_authority::ResourceProfile::Expanded,
        );
    let state = crate::scratch_state::scratch_daemon();
    lock_recover(&state.licensed_features, "licensed_features")
        .insert("execution_backends".to_string());

    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("workspaceRoot", &root.to_string_lossy())
        .finish();
    let request = Request::post(format!("/execution/workspaces?{query}"))
        .header("content-type", "application/json")
        .body(Body::from(r#"{"backendId":"local","workspaceId":"w2238"}"#))
        .expect("execution workspace request");
    let response = execution_routes()
        .with_state(rightkit_agent_server_commands::composition::extensions_ctx(
            &state,
        ))
        .oneshot(request)
        .await
        .expect("execution workspace route");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("response body");
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let reply: Value = serde_json::from_slice(&bytes).expect("execution workspace reply");
    let schema = schema_checks::component("CreateExecutionWorkspaceResponse");
    let found = schema_checks::object_violations(&schema, &reply, "reply");
    assert!(found.is_empty(), "{}", found.join("\n"));
}
