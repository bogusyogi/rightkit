//! Per-session tool-source status (#1245): every state, and nothing secret in the report.
use std::collections::BTreeMap;

use rightkit_mcp::trust::ServerSource;
use rightkit_mcp::{
    engine_source_status, session_source_status, EngineConnection, EngineSource, ServerEntry,
    ServerSpec, SessionDiscovery, SourceState, SourceStatus, TrustStore,
};

const SECRET: &str = "sk-status-secret";

fn spec() -> ServerSpec {
    ServerSpec::Stdio {
        command: format!("/opt/{SECRET}/server"),
        args: vec![format!("--token={SECRET}")],
        env: BTreeMap::from([("API_KEY".to_string(), SECRET.to_string())]),
        cwd: None,
    }
}

fn entry(name: &str, source: ServerSource) -> ServerEntry {
    ServerEntry {
        name: name.to_string(),
        spec: spec(),
        source,
    }
}

fn mounted(name: &str, connection: EngineConnection) -> EngineSource {
    EngineSource {
        name: name.to_string(),
        connection,
    }
}

fn states(statuses: &[SourceStatus]) -> Vec<(&str, SourceState, usize)> {
    statuses
        .iter()
        .map(|status| (status.name.as_str(), status.state, status.tools))
        .collect()
}

#[test]
fn every_engine_connection_has_its_state() {
    let held = [
        mounted("ready", EngineConnection::Connected { tools: 2 }),
        mounted("empty", EngineConnection::Connected { tools: 0 }),
        mounted("starting", EngineConnection::Starting),
        mounted("failed", EngineConnection::Failed),
        mounted("auth", EngineConnection::NeedsAuth),
        mounted("off", EngineConnection::Disabled),
    ];
    assert_eq!(
        states(&engine_source_status(&held)),
        [
            ("ready", SourceState::Ready, 2),
            ("empty", SourceState::NoTools, 0),
            ("starting", SourceState::Pending, 0),
            ("failed", SourceState::Failed, 0),
            ("auth", SourceState::NeedsAuth, 0),
            ("off", SourceState::Disabled, 0),
        ]
    );
}

#[test]
fn permission_and_discovery_decide_the_rest() {
    let mut trust = TrustStore::new();
    trust.deny("work", "denied", &spec());
    let workspace = || ServerSource::Workspace("work".to_string());
    let configured = [
        entry("denied", workspace()),
        entry("unapproved", workspace()),
        entry("late", ServerSource::User),
    ];
    let late = |discovery: SessionDiscovery| {
        let statuses = session_source_status(&configured, &discovery, &trust);
        assert_eq!(statuses[0].state, SourceState::Disabled);
        assert_eq!(statuses[1].state, SourceState::Pending);
        statuses[2].state
    };
    assert_eq!(
        late(SessionDiscovery::Sources(Vec::new())),
        SourceState::NotMounted
    );
    assert_eq!(
        late(SessionDiscovery::Unavailable),
        SourceState::DiscoveryUnavailable
    );
    assert_eq!(late(SessionDiscovery::Failed), SourceState::DiscoveryFailed);
}

#[test]
fn the_report_carries_no_command_argument_or_environment_value() {
    let statuses = session_source_status(
        &[entry("tools", ServerSource::User)],
        &SessionDiscovery::Sources(vec![mounted("tools", EngineConnection::Failed)]),
        &TrustStore::new(),
    );
    let report = serde_json::to_string(&statuses).expect("statuses serialize");
    assert!(!report.contains(SECRET));
    assert_eq!(report, r#"[{"name":"tools","state":"failed","tools":0}]"#);
}
