
use super::*;
use crate::driver_host::cli_runtime::adapter::AgentKind;
use crate::driver_host::cli_runtime::ids::CliTransportKind;
use crate::driver_host::cli_runtime::ids::{CliAccountProfileId, HarnessRequirements};
use crate::driver_host::contracts::DriverKind;

fn open_native_root() -> (HostNativeExecutor, AgentRuntimeHandle) {
    let exec = HostNativeExecutor::new();
    let backend = AgentRuntimeBackend::HostNative {
        agent_kind: AgentKind::Root,
        model_id: "n/a".into(),
    };
    let handle = futures::executor::block_on(exec.open_agent(OpenAgentRequest {
        session_id: "s".into(),
        agent_id: "a".into(),
        role: "coder".into(),
        parent_agent_id: None,
        backend,
        tool_ceiling: vec![],
        worktree_id: None,
    }))
    .unwrap();
    (exec, handle)
}

#[test]
fn native_root_run_turn_returns_completed() {
    let (exec, handle) = open_native_root();
    let result = futures::executor::block_on(exec.run_turn(
        &handle,
        AgentTurnRequest {
            agent_kind: AgentKind::Root,
            prompt: "noop".into(),
            continuation_token: None,
        },
    ))
    .unwrap();
    assert_eq!(result.status, AgentTurnStatus::Completed);
    assert!(result.final_text.is_empty());
}

#[test]
fn open_agent_rejects_cli_backend_for_native_executor() {
    let exec = HostNativeExecutor::new();
    let backend = AgentRuntimeBackend::AuthenticatedCli {
        agent_kind: AgentKind::Root,
        provider_id: CliProviderId::new("claude"),
        model_id: None,
        account_profile_id: CliAccountProfileId::new("claude/default"),
    };
    let error = futures::executor::block_on(exec.open_agent(OpenAgentRequest {
        session_id: "s".into(),
        agent_id: "a".into(),
        role: "coder".into(),
        parent_agent_id: None,
        backend,
        tool_ceiling: vec![],
        worktree_id: None,
    }))
    .unwrap_err();
    assert_eq!(error.code, "backend_mismatch");
}

#[test]
fn native_child_run_turn_errors_without_conductor() {
    let exec = HostNativeExecutor::new();
    let backend = AgentRuntimeBackend::HostNative {
        agent_kind: AgentKind::Child,
        model_id: "n/a".into(),
    };
    let handle = futures::executor::block_on(exec.open_agent(OpenAgentRequest {
        session_id: "s".into(),
        agent_id: "a".into(),
        role: "challenger".into(),
        parent_agent_id: Some("parent".into()),
        backend,
        tool_ceiling: vec![],
        worktree_id: None,
    }))
    .unwrap();
    let error = futures::executor::block_on(exec.run_turn(
        &handle,
        AgentTurnRequest {
            agent_kind: AgentKind::Child,
            prompt: "do it".into(),
            continuation_token: None,
        },
    ))
    .unwrap_err();
    assert_eq!(error.code, "no_conductor");
}

#[test]
fn native_child_run_turn_delegates_to_conductor() {
    use std::sync::Mutex;

    struct FixedConductor {
        captured: Mutex<Vec<(String, String, String, String)>>,
    }

    #[async_trait]
    impl NativeConductor for FixedConductor {
        async fn run_native_turn(
            &self,
            session_id: &str,
            agent_id: &str,
            role: &str,
            prompt: &str,
        ) -> Result<String, NativeConductorError> {
            self.captured.lock().unwrap().push((
                session_id.to_string(),
                agent_id.to_string(),
                role.to_string(),
                prompt.to_string(),
            ));
            Ok("conductor answer".to_string())
        }
    }

    let conductor = Arc::new(FixedConductor {
        captured: Mutex::new(Vec::new()),
    });
    let exec = HostNativeExecutor::new().with_conductor(conductor.clone());
    let backend = AgentRuntimeBackend::HostNative {
        agent_kind: AgentKind::Child,
        model_id: "n/a".into(),
    };
    let handle = futures::executor::block_on(exec.open_agent(OpenAgentRequest {
        session_id: "s".into(),
        agent_id: "a".into(),
        role: "challenger".into(),
        parent_agent_id: Some("parent".into()),
        backend,
        tool_ceiling: vec![],
        worktree_id: None,
    }))
    .unwrap();
    let result = futures::executor::block_on(exec.run_turn(
        &handle,
        AgentTurnRequest {
            agent_kind: AgentKind::Child,
            prompt: "do it".into(),
            continuation_token: None,
        },
    ))
    .unwrap();
    assert_eq!(result.status, AgentTurnStatus::Completed);
    assert_eq!(result.final_text, "conductor answer");
    let captured = conductor.captured.lock().unwrap().clone();
    assert_eq!(
        captured,
        vec![(
            "s".to_string(),
            "a".to_string(),
            "challenger".to_string(),
            "do it".to_string()
        )]
    );
}

#[tokio::test]
async fn fold_turn_result_returns_completed_with_delta_text() {
    let (tx, mut rx) = mpsc::channel(8);
    tx.send(NormalizedEvent {
        event_key: "k1".into(),
        driver: DriverKind::Claude,
        source_offset: 1,
        vendor_method: "stream_event".into(),
        kind: NormalizedEventKind::AssistantDelta {
            text: "hello ".into(),
        },
    })
    .await
    .unwrap();
    tx.send(NormalizedEvent {
        event_key: "k2".into(),
        driver: DriverKind::Claude,
        source_offset: 2,
        vendor_method: "stream_event".into(),
        kind: NormalizedEventKind::AssistantDelta {
            text: "world".into(),
        },
    })
    .await
    .unwrap();
    tx.send(NormalizedEvent {
        event_key: "k3".into(),
        driver: DriverKind::Claude,
        source_offset: 3,
        vendor_method: "result".into(),
        kind: NormalizedEventKind::TurnCompleted,
    })
    .await
    .unwrap();
    drop(tx);
    let (status, text) = fold_turn_result(&mut rx).await.unwrap();
    assert_eq!(status, AgentTurnStatus::Completed);
    assert_eq!(text, "hello world");
}

#[tokio::test]
async fn fold_turn_result_returns_failed_when_event_stream_closes_without_terminal() {
    let (tx, mut rx) = mpsc::channel(2);
    tx.send(NormalizedEvent {
        event_key: "k1".into(),
        driver: DriverKind::Codex,
        source_offset: 1,
        vendor_method: "item/agentMessage/delta".into(),
        kind: NormalizedEventKind::AssistantDelta {
            text: "partial".into(),
        },
    })
    .await
    .unwrap();
    drop(tx);
    let (status, text) = fold_turn_result(&mut rx).await.unwrap();
    assert_eq!(status, AgentTurnStatus::Failed);
    assert!(text.contains("partial"));
    assert!(text.contains("closed without a terminal result"));
}

#[tokio::test]
async fn fold_turn_result_returns_failed_when_turn_failed() {
    let (tx, mut rx) = mpsc::channel(2);
    tx.send(NormalizedEvent {
        event_key: "k1".into(),
        driver: DriverKind::Codex,
        source_offset: 1,
        vendor_method: "turn/completed".into(),
        kind: NormalizedEventKind::TurnFailed {
            message: "boom".into(),
            reason: None,
        },
    })
    .await
    .unwrap();
    drop(tx);
    let (status, text) = fold_turn_result(&mut rx).await.unwrap();
    assert_eq!(status, AgentTurnStatus::Failed);
    assert!(text.contains("boom"));
}

#[test]
fn agent_kind_default_is_root() {
    assert_eq!(AgentKind::default(), AgentKind::Root);
}

#[test]
fn registry_retains_registered_cli_provider() {
    use crate::driver_host::cli_runtime::providers::claude::ClaudeAdapter;
    use crate::driver_host::cli_runtime::providers::codex::CodexAdapter;

    let registry = Arc::new(CliAdapterRegistry::new());
    let _ = registry.register_adapter(Arc::new(ClaudeAdapter::new())
        as Arc<dyn crate::driver_host::cli_runtime::adapter::CliProviderAdapter>);
    let _ = registry.register_adapter(Arc::new(CodexAdapter::new())
        as Arc<dyn crate::driver_host::cli_runtime::adapter::CliProviderAdapter>);

    assert!(registry.adapter(&CliProviderId::new("claude")).is_some());
}

#[test]
fn registry_rejects_inconsistent_acp_provider() {
    let registry = Arc::new(CliAdapterRegistry::new());
    // A hand-rolled adapter on a transport other than Claude's or Codex's.
    struct AcpAdapter;
    #[async_trait]
    impl crate::driver_host::cli_runtime::adapter::CliProviderAdapter for AcpAdapter {
        fn id(&self) -> &CliProviderId {
            static ID: std::sync::OnceLock<CliProviderId> = std::sync::OnceLock::new();
            ID.get_or_init(|| CliProviderId::new("grok"))
        }
        fn display_name(&self) -> &'static str {
            "Grok"
        }
        fn transport_kind(&self) -> CliTransportKind {
            CliTransportKind::Acp
        }
        async fn discover(
            &self,
            _profile: &crate::driver_host::cli_runtime::ids::CliAccountProfile,
        ) -> Result<
            crate::driver_host::cli_runtime::adapter::CliDiscovery,
            crate::driver_host::cli_runtime::adapter::CliAdapterError,
        > {
            unimplemented!()
        }
        async fn authentication_status(
            &self,
            _profile: &crate::driver_host::cli_runtime::ids::CliAccountProfile,
        ) -> Result<
            crate::driver_host::cli_runtime::adapter::CliAuthenticationStatus,
            crate::driver_host::cli_runtime::adapter::CliAdapterError,
        > {
            unimplemented!()
        }
        async fn list_models(
            &self,
            _profile: &crate::driver_host::cli_runtime::ids::CliAccountProfile,
        ) -> Result<
            crate::driver_host::cli_runtime::adapter::CliModelCatalog,
            crate::driver_host::cli_runtime::adapter::CliAdapterError,
        > {
            unimplemented!()
        }
        async fn build_launch(
            &self,
            _request: &crate::driver_host::cli_runtime::adapter::CliLaunchRequest,
        ) -> Result<
            crate::driver_host::cli_runtime::adapter::CliLaunchSpec,
            crate::driver_host::cli_runtime::adapter::CliAdapterError,
        > {
            unimplemented!()
        }
        fn capabilities(&self) -> crate::driver_host::cli_runtime::ids::CliProviderCapabilities {
            crate::driver_host::cli_runtime::ids::CliProviderCapabilities::default()
        }
        fn harness_requirements(&self) -> HarnessRequirements {
            HarnessRequirements::default()
        }
        fn qualification_suite(
            &self,
        ) -> &'static [crate::driver_host::cli_runtime::ids::QualificationProbe] {
            &[]
        }
        fn normalize_provider_event(
            &self,
            _event: serde_json::Value,
        ) -> Result<
            Option<crate::driver_host::contracts::NormalizedEvent>,
            crate::driver_host::cli_runtime::adapter::CliAdapterError,
        > {
            Ok(None)
        }
    }
    let error = registry
        .register_adapter(Arc::new(AcpAdapter)
            as Arc<dyn crate::driver_host::cli_runtime::adapter::CliProviderAdapter>)
        .expect_err("inconsistent default requirements must be rejected");
    assert!(matches!(
        error,
        crate::driver_host::cli_runtime::registry::RegistryError::InconsistentRequirements(_)
    ));
}

#[test]
fn dropped_turn_returns_the_event_receiver_to_its_session() {
    let sessions: Arc<Mutex<HashMap<String, mpsc::Receiver<NormalizedEvent>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let (_tx, rx) = mpsc::channel(1);
    drop(SessionReceiverGuard {
        sessions: sessions.clone(),
        binding_id: "binding-1".into(),
        receiver: Some(rx),
    });
    assert!(sessions.lock().unwrap().contains_key("binding-1"));
}
