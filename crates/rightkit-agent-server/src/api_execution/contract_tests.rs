//! The execution handlers' replies against the contract's response schemas (rightkit#2238,
//! orthic#36 proposal 115).

use super::*;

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

    let (status, Json(reply)) = create_execution_workspace(
        State(state),
        HeaderMap::new(),
        Query(ExecutionWorkspaceQuery {
            workspace_root: Some(root.display().to_string()),
        }),
        Json(CreateExecutionWorkspaceRequest {
            backend_id: "local".to_string(),
            workspace_id: Some("w2238".to_string()),
            name: None,
        }),
    )
    .await
    .unwrap_or_else(|error| panic!("the handler refused: {}", error.message));
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(status, StatusCode::CREATED);
    let schema = crate::api_contract::schema_checks::component("CreateExecutionWorkspaceResponse");
    let found = crate::api_contract::schema_checks::object_violations(&schema, &reply, "reply");
    assert!(found.is_empty(), "{}", found.join("\n"));
}
