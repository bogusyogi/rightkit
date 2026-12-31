use super::*;

pub(super) fn records_from_events(
    state: &ExtensionsCtx,
    events: Vec<ProtocolEvent>,
) -> Vec<ToolInvocationRecord> {
    builders_from_events(state, events)
        .into_values()
        .map(InvocationBuilder::into_record)
        .collect()
}

pub(super) fn builders_from_events(
    state: &ExtensionsCtx,
    events: Vec<ProtocolEvent>,
) -> BTreeMap<String, InvocationBuilder> {
    replay_invocations(
        tool_schema_versions(state),
        &state.tool_invocation_cancellations,
        events,
    )
}
