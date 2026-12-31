use super::*;

pub(super) async fn storage_records_for_session(
    state: &ExtensionsCtx,
    session_id: &str,
) -> Option<Vec<ToolInvocationRecord>> {
    let storage = state.storage.as_ref()?.clone();
    let session_id = session_id.to_string();
    tokio::task::spawn_blocking(move || {
        let store = storage.blocking_lock();
        store
            .list_tool_invocations_for_session(&session_id)
            .ok()
            .map(|rows| rows.into_iter().map(record_from_storage_row).collect())
    })
    .await
    .ok()
    .flatten()
}

pub(super) async fn storage_record_by_id(
    state: &ExtensionsCtx,
    invocation_id: &str,
) -> Option<ToolInvocationRecord> {
    let storage = state.storage.as_ref()?.clone();
    let invocation_id = invocation_id.to_string();
    tokio::task::spawn_blocking(move || {
        let store = storage.blocking_lock();
        store
            .get_tool_invocation(&invocation_id)
            .ok()
            .flatten()
            .map(record_from_storage_row)
    })
    .await
    .ok()
    .flatten()
}

pub(super) async fn storage_events_by_invocation(
    state: &ExtensionsCtx,
    invocation_id: &str,
) -> Option<Vec<ToolInvocationEventRow>> {
    let storage = state.storage.as_ref()?.clone();
    let invocation_id = invocation_id.to_string();
    tokio::task::spawn_blocking(move || {
        let store = storage.blocking_lock();
        store
            .list_tool_invocation_events(&invocation_id)
            .ok()
            .map(|rows| rows.into_iter().map(event_from_storage_row).collect())
    })
    .await
    .ok()
    .flatten()
}

pub(super) fn tool_schema_versions(state: &ExtensionsCtx) -> HashMap<String, String> {
    let mut registry = ToolRegistry::build_default_with_plugins(state.plugin_dir.clone());
    crate::host_options::apply_tool_registry_controls(&mut registry);
    registry
        .all()
        .iter()
        .map(|tool| {
            let schema = tool.input_schema();
            (
                tool.name().to_string(),
                schema_version(tool.name(), &schema),
            )
        })
        .collect()
}
