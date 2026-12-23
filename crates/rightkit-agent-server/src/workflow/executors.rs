//! Daemon-side executor adapters. Runtime ports are injected by daemon startup;
//! missing ports fail closed.

#![forbid(unsafe_code)]

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{SystemTime, UNIX_EPOCH};

use thiserror::Error;
use tracing::warn;

#[cfg(feature = "workflow-a2a-env")]
use rightkit_workflow::control_plane::a2a::validate_descriptor;
use rightkit_workflow::control_plane::a2a::{
    classify_output, validate_admission, workspace_contains, A2aExecutorDescriptor,
    A2aIdentityProof, A2aIdentityVerifier, A2aResult,
};
use rightkit_workflow::control_plane::context::ContextManifest;
use rightkit_workflow::control_plane::domain::{Capability, FailureClass, NodeKind, NodeSpec};
use rightkit_workflow::control_plane::executors::{ExecutorAdapter, ExecutorError, NodeOutput};

// ─── Errors ──────────────────────────────────────────────────────────────────

/// Typed failures specific to the native / conductor adapters. These are
/// *adapter-side* errors distinct from
/// [`ExecutorError`](rightkit_workflow::control_plane::executors::ExecutorError) which is
/// the cross-adapter contract error. Daemon-side errors are richer because
/// they have access to runtime state (storage, providers, telemetry).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AdapterError {
    /// The adapter failed to translate the manifest into a runtime
    /// request shape. The reducer maps this to
    /// [`FailureClass::InvalidBinding`](rightkit_workflow::control_plane::domain::FailureClass::InvalidBinding).
    /// Only the environment-driven A2A transport builds it, so it exists with
    /// the `workflow-a2a-env` feature.
    #[cfg(feature = "workflow-a2a-env")]
    #[error("adapter `{adapter}` could not project manifest: {reason}")]
    ProjectionFailed {
        /// Name of the adapter that failed.
        adapter: &'static str,
        /// Why projection failed.
        reason: String,
    },
}

/// Identity & local cancellation state for one A2A attempt. Retry attempts
/// receive distinct ids, so timeout cancellation cannot target later work.
#[derive(Debug, Clone)]
pub struct A2aAttempt {
    id: Arc<str>,
    cancelled: Arc<AtomicBool>,
}

impl A2aAttempt {
    pub fn from_manifest(manifest: &ContextManifest) -> Self {
        let provenance = manifest.provenance();
        Self {
            id: Arc::from(format!(
                "{}:{}:{}",
                provenance.run_id, provenance.node_id, provenance.reducer_revision
            )),
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Stable transport key for this attempt.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Transport implementations should stop before starting new work when
    /// this flag is set.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn request_cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

/// Bounded A2A lane. Construction requires a validated descriptor; execution
/// remains fail-closed until daemon supplies a trusted transport port.
pub struct A2aAdapter {
    descriptor: A2aExecutorDescriptor,
    verifier: Option<Arc<dyn A2aIdentityVerifier + Send + Sync>>,
    transport: Option<Arc<dyn A2aExecutionPort>>,
}

impl A2aAdapter {
    /// Construct a live adapter only when both trust verification & transport
    /// are injected by daemon startup. Runtime execution remains fail-closed.
    #[cfg(feature = "workflow-a2a-env")]
    pub fn with_transport(
        descriptor: A2aExecutorDescriptor,
        verifier: Arc<dyn A2aIdentityVerifier + Send + Sync>,
        transport: Arc<dyn A2aExecutionPort>,
    ) -> Result<Self, String> {
        validate_descriptor(&descriptor).map_err(|e| e.to_string())?;
        Ok(Self {
            descriptor,
            verifier: Some(verifier),
            transport: Some(transport),
        })
    }

    /// Descriptor workspace used by dispatcher-level workflow containment.
    pub fn workspace_root(&self) -> &str {
        &self.descriptor.workspace_root
    }

    /// Stable executor binding used by workflow admission to prevent a node
    /// from silently dispatching to a different injected remote executor.
    pub fn executor_id(&self) -> &str {
        &self.descriptor.executor_id
    }

    /// Request cancellation after dispatcher deadline expiry. An absent
    /// transport remains a typed failure rather than a best-effort success.
    pub fn cancel(&self, attempt: &A2aAttempt) -> Result<(), ExecutorError> {
        attempt.request_cancel();
        let transport = self
            .transport
            .as_ref()
            .ok_or_else(|| ExecutorError::internal("a2a", "remote transport is not configured"))?;
        transport.cancel(attempt).map_err(ExecutorError::from)
    }

    /// Validate all daemon/workflow admission inputs before starting remote
    /// work. The dispatcher calls this outside its blocking execution task so
    /// an untrusted descriptor cannot reach transport merely by being wired.
    pub fn validate_workflow_admission(
        &self,
        spec: &NodeSpec,
        manifest: &ContextManifest,
        workflow_workspace_root: &str,
    ) -> Result<(), ExecutorError> {
        let verifier = self
            .verifier
            .as_ref()
            .ok_or_else(|| ExecutorError::internal("a2a", "identity verifier unavailable"))?;
        let transport = self
            .transport
            .as_ref()
            .ok_or_else(|| ExecutorError::internal("a2a", "remote transport is not configured"))?;
        self.validate_manifest_budget(manifest)?;
        for required in self.required_capabilities(spec) {
            if !manifest.capabilities().contains(&required) {
                return Err(ExecutorError::CapabilityDenied {
                    adapter: "a2a",
                    required: required.to_string(),
                    kind: spec.kind,
                });
            }
        }
        if !workspace_contains(workflow_workspace_root, &self.descriptor.workspace_root) {
            return Err(ExecutorError::InvalidManifest {
                adapter: "a2a",
                reason: "descriptor workspace escapes workflow workspace".into(),
            });
        }
        validate_admission(
            &self.descriptor,
            &transport.identity_proof(),
            manifest.capabilities(),
            transport.local_workspace_root(),
            verifier.as_ref(),
        )
        .map_err(|error| ExecutorError::InvalidManifest {
            adapter: "a2a",
            reason: error.to_string(),
        })
    }
}

impl A2aAdapter {
    /// Execute one attempt with cancellation bound to its provenance.
    pub fn execute_attempt(
        &self,
        spec: &NodeSpec,
        manifest: &ContextManifest,
        attempt: &A2aAttempt,
    ) -> Result<NodeOutput, ExecutorError> {
        ensure_supported_kind(self.name(), spec)?;
        if attempt.is_cancelled() {
            return Ok(NodeOutput::Cancelled {
                reason: "A2A attempt was cancelled before dispatch".into(),
            });
        }
        let verifier = self
            .verifier
            .as_ref()
            .ok_or_else(|| ExecutorError::internal("a2a", "identity verifier unavailable"))?;
        let transport = self
            .transport
            .as_ref()
            .ok_or_else(|| ExecutorError::internal("a2a", "remote transport is not configured"))?;
        self.validate_manifest_budget(manifest)?;
        for required in self.required_capabilities(spec) {
            if !manifest.capabilities().contains(&required) {
                return Err(ExecutorError::CapabilityDenied {
                    adapter: "a2a",
                    required: required.to_string(),
                    kind: spec.kind,
                });
            }
        }
        validate_admission(
            &self.descriptor,
            &transport.identity_proof(),
            manifest.capabilities(),
            transport.local_workspace_root(),
            verifier.as_ref(),
        )
        .map_err(|e| ExecutorError::InvalidManifest {
            adapter: "a2a",
            reason: e.to_string(),
        })?;
        let output = transport
            .execute(spec, manifest, attempt)
            .map_err(ExecutorError::from)?;
        if attempt.is_cancelled() {
            return Ok(NodeOutput::Cancelled {
                reason: "A2A attempt was cancelled during dispatch".into(),
            });
        }
        match output {
            NodeOutput::Success {
                ref output_json,
                cost_usd_micros,
                tokens_used,
                ..
            } => {
                if let Some(max_tokens) = manifest.budget().max_tokens {
                    if tokens_used > max_tokens {
                        return Ok(NodeOutput::Failure {
                            class: FailureClass::BudgetExceeded,
                            message: "A2A executor exceeded manifest token budget".into(),
                            retryable: false,
                        });
                    }
                }
                if let Some(max_cost) = manifest.budget().max_cost_usd_micros {
                    if cost_usd_micros > max_cost {
                        return Ok(NodeOutput::Failure {
                            class: FailureClass::BudgetExceeded,
                            message: "A2A executor exceeded manifest cost budget".into(),
                            retryable: false,
                        });
                    }
                }
                match classify_output(output_json, self.descriptor.result_schema_version) {
                    A2aResult::Validated { .. } => Ok(output),
                    A2aResult::Quarantined { reason, .. }
                    | A2aResult::Invalid { reason }
                    | A2aResult::Untrusted { reason } => Ok(NodeOutput::Failure {
                        class: FailureClass::InvalidOutput,
                        message: bound_a2a_message(reason),
                        retryable: false,
                    }),
                }
            }
            other => Ok(other),
        }
    }

    fn validate_manifest_budget(&self, manifest: &ContextManifest) -> Result<(), ExecutorError> {
        let max_tokens =
            manifest
                .budget()
                .max_tokens
                .ok_or_else(|| ExecutorError::InvalidManifest {
                    adapter: "a2a",
                    reason: "manifest lacks bounded token budget".into(),
                })?;
        if max_tokens > self.descriptor.max_budget_tokens {
            return Err(ExecutorError::InvalidManifest {
                adapter: "a2a",
                reason: "manifest token budget exceeds A2A descriptor".into(),
            });
        }
        let deadline =
            manifest
                .budget()
                .deadline_unix_ms
                .ok_or_else(|| ExecutorError::InvalidManifest {
                    adapter: "a2a",
                    reason: "manifest lacks bounded wall-clock budget".into(),
                })?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| ExecutorError::internal("a2a", error.to_string()))?
            .as_millis() as i64;
        let remaining = deadline.saturating_sub(now);
        if remaining <= 0 {
            return Err(ExecutorError::InvalidManifest {
                adapter: "a2a",
                reason: "manifest deadline expired".into(),
            });
        }
        if remaining as u64 > self.descriptor.max_wall_clock_ms {
            return Err(ExecutorError::InvalidManifest {
                adapter: "a2a",
                reason: "manifest wall-clock budget exceeds A2A descriptor".into(),
            });
        }
        Ok(())
    }
}

fn bound_a2a_message(message: String) -> String {
    message.chars().take(1024).collect()
}

impl ExecutorAdapter for A2aAdapter {
    fn name(&self) -> &'static str {
        "a2a"
    }
    fn supports(&self, kind: NodeKind) -> bool {
        matches!(kind, NodeKind::Agent | NodeKind::Recipe)
    }
    fn check_capability(
        &self,
        spec: &NodeSpec,
        manifest: &ContextManifest,
    ) -> Result<(), ExecutorError> {
        ensure_supported_kind(self.name(), spec)?;
        for required in self.required_capabilities(spec) {
            if !manifest.capabilities().contains(&required) {
                return Err(ExecutorError::CapabilityDenied {
                    adapter: "a2a",
                    required: required.to_string(),
                    kind: spec.kind,
                });
            }
        }
        Ok(())
    }
    fn required_capabilities(&self, _spec: &NodeSpec) -> Vec<Capability> {
        self.descriptor.capabilities.as_slice().to_vec()
    }
    fn execute(
        &self,
        spec: &NodeSpec,
        manifest: &ContextManifest,
    ) -> Result<NodeOutput, ExecutorError> {
        self.execute_attempt(spec, manifest, &A2aAttempt::from_manifest(manifest))
    }
}

impl From<AdapterError> for ExecutorError {
    fn from(err: AdapterError) -> Self {
        // The dispatcher / reducer only sees [`ExecutorError`]. Map
        // adapter-side errors into the cross-adapter variants so a
        // reducer looking at the journal sees consistent shapes.
        match err {
            #[cfg(feature = "workflow-a2a-env")]
            AdapterError::ProjectionFailed { adapter, reason } => {
                ExecutorError::InvalidManifest { adapter, reason }
            }
        }
    }
}

// ─── Shared helpers ──────────────────────────────────────────────────────────

fn ensure_supported_kind(adapter_name: &'static str, spec: &NodeSpec) -> Result<(), ExecutorError> {
    match spec.kind {
        NodeKind::Agent | NodeKind::Recipe => Ok(()),
        other => {
            warn!(
                target: "agent_server.workflow.executors",
                adapter = adapter_name,
                kind = ?other,
                "adapter received unsupported kind"
            );
            Err(ExecutorError::UnsupportedKind(adapter_name))
        }
    }
}

/// Trusted A2A transport port. The proof is supplied by transport handshake;
/// adapter validates it before delegating each node attempt.
pub trait A2aExecutionPort: Send + Sync {
    /// Local workspace boundary supplied by daemon startup.
    fn local_workspace_root(&self) -> &str;
    fn identity_proof(&self) -> A2aIdentityProof;
    fn execute(
        &self,
        spec: &NodeSpec,
        manifest: &ContextManifest,
        attempt: &A2aAttempt,
    ) -> Result<NodeOutput, AdapterError>;
    /// Cooperatively stop active remote work after its admitted deadline.
    /// Implementations must fail when no cancellation channel exists.
    fn cancel(&self, attempt: &A2aAttempt) -> Result<(), AdapterError>;
}

// ─── Daemon-startup A2A runtime ports (environment-driven; feature `workflow-a2a-env`) ───────

#[cfg(feature = "workflow-a2a-env")]
mod a2a_environment;
#[cfg(feature = "workflow-a2a-env")]
pub use a2a_environment::try_build_daemon_a2a_adapter;

#[cfg(all(test, feature = "workflow-a2a-env"))]
mod tests {
    use super::*;
    use rightkit_workflow::control_plane::context::{ContextBudget, ContextBuilder};
    use rightkit_workflow::control_plane::domain::{
        BackoffStrategy, CapabilitySet, EdgeSpec, RetryPolicy,
    };
    use rightkit_workflow::control_plane::domain::{NodeId, RunId};
    use rightkit_workflow::control_plane::ids::Prefix;
    use std::sync::atomic::AtomicUsize;

    fn run_id(s: &str) -> RunId {
        RunId::new(Prefix::WorkflowRun, s)
    }

    fn node_id(s: &str) -> NodeId {
        NodeId::new(Prefix::NodeRun, s)
    }

    fn spec(kind: NodeKind) -> NodeSpec {
        NodeSpec {
            id: format!("n_test_{kind:?}"),
            kind,
            label: None,
            capabilities: CapabilitySet::empty(),
            edges: Vec::<EdgeSpec>::new(),
            retry: RetryPolicy {
                max_attempts: 1,
                backoff: BackoffStrategy::Fixed { delay_ms: 100 },
                retryable: Vec::new(),
            },
            config: Default::default(),
        }
    }

    fn bounded_manifest() -> ContextManifest {
        ContextBuilder::new("v1")
            .with_provenance(run_id("r1"), node_id("n1"), 0)
            .with_capabilities(CapabilitySet::from_iter([Capability::new("model.call")]))
            .with_budget(ContextBudget {
                deadline_unix_ms: Some(
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .expect("clock")
                        .as_millis() as i64
                        + 5_000,
                ),
                max_tokens: Some(100),
                max_cost_usd_micros: Some(10),
                ..ContextBudget::unbounded()
            })
            .build()
            .expect("build bounded manifest")
    }

    fn a2a_descriptor() -> A2aExecutorDescriptor {
        A2aExecutorDescriptor {
            executor_id: "exec-1".into(),
            identity_did: "did:example:exec-1".into(),
            capabilities: CapabilitySet::from_iter([Capability::new("model.call")]),
            max_budget_tokens: 1000,
            max_wall_clock_ms: 5000,
            workspace_root: "/workspace".into(),
            cancellation_token_kind: "cooperative".into(),
            result_schema_version: 1,
            trust_root_pubkey_hash: "deadbeef".into(),
        }
    }

    struct AcceptA2aIdentity;

    impl A2aIdentityVerifier for AcceptA2aIdentity {
        fn verify(&self, _: &A2aExecutorDescriptor, _: &A2aIdentityProof) -> Result<(), String> {
            Ok(())
        }
    }

    struct StubA2aTransport {
        output: NodeOutput,
        cancellations: Arc<AtomicUsize>,
    }

    impl A2aExecutionPort for StubA2aTransport {
        fn local_workspace_root(&self) -> &str {
            "/workspace"
        }

        fn identity_proof(&self) -> A2aIdentityProof {
            A2aIdentityProof {
                key_id: "key-1".into(),
                algorithm: "ed25519".into(),
                signed_payload_hash: "sha256:abc".into(),
                signature: vec![1],
            }
        }

        fn execute(
            &self,
            _: &NodeSpec,
            _: &ContextManifest,
            _: &A2aAttempt,
        ) -> Result<NodeOutput, AdapterError> {
            Ok(self.output.clone())
        }

        fn cancel(&self, _: &A2aAttempt) -> Result<(), AdapterError> {
            self.cancellations.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    fn live_adapter(output: NodeOutput) -> (A2aAdapter, Arc<AtomicUsize>) {
        let cancellations = Arc::new(AtomicUsize::new(0));
        let transport = Arc::new(StubA2aTransport {
            output,
            cancellations: Arc::clone(&cancellations),
        });
        let adapter =
            A2aAdapter::with_transport(a2a_descriptor(), Arc::new(AcceptA2aIdentity), transport)
                .expect("live adapter");
        (adapter, cancellations)
    }

    #[test]
    fn a2a_adapter_admits_only_bounded_verified_work() {
        let (adapter, _) = live_adapter(NodeOutput::Success {
            output_json: serde_json::json!({"result": "ok"}),
            artifacts: Vec::new(),
            cost_usd_micros: 1,
            tokens_used: 7,
        });
        adapter
            .validate_workflow_admission(&spec(NodeKind::Agent), &bounded_manifest(), "/workspace")
            .expect("bounded verified admission");
        let attempt = A2aAttempt::from_manifest(&bounded_manifest());
        assert!(matches!(
            adapter.execute_attempt(&spec(NodeKind::Agent), &bounded_manifest(), &attempt),
            Ok(NodeOutput::Success { .. })
        ));
    }

    #[test]
    fn a2a_adapter_rejects_usage_over_manifest_budget_and_cancels_by_attempt() {
        let (adapter, cancellations) = live_adapter(NodeOutput::Success {
            output_json: serde_json::json!({"result": "ok"}),
            artifacts: Vec::new(),
            cost_usd_micros: 1,
            tokens_used: 101,
        });
        let manifest = bounded_manifest();
        let attempt = A2aAttempt::from_manifest(&manifest);
        assert!(matches!(
            adapter.execute_attempt(&spec(NodeKind::Agent), &manifest, &attempt),
            Ok(NodeOutput::Failure {
                class: FailureClass::BudgetExceeded,
                ..
            })
        ));
        adapter.cancel(&attempt).expect("transport cancellation");
        assert!(attempt.is_cancelled());
        assert_eq!(cancellations.load(Ordering::SeqCst), 1);
    }
}
