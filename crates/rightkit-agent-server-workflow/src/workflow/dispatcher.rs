//! Boundary between durable workflow execution and the host that runs a node.
#![forbid(unsafe_code)]
use async_trait::async_trait;
use rightkit_workflow::control_plane::{
    context::ContextManifest,
    domain::FailureClass,
    prelude::{CompiledPlan, NodeSpec},
};
use std::collections::HashMap;
use thiserror::Error;

/// Result of executing one node. Carries the node's typed output plus the
/// accounting fields the daemon needs to advance lifecycle / budget tracking.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct NodeOutput {
    /// Structured, schema-bound node result. Serialized into the
    /// `workflow_node_states` projection by the executor that returns it.
    pub output_json: serde_json::Value,
    /// Artifact ids (relative to the workspace) the node produced.
    pub artifacts: Vec<String>,
    /// Cost in micros of a US dollar. Mirrors the
    /// `{app}_budget::BudgetLedger::record_cost` shape so the same units
    /// roll into the workflow budget.
    pub cost_usd_micros: u64,
    /// Total tokens consumed across all provider calls in this node.
    pub tokens_used: u64,
}

/// Typed failure surfaced by runtime dispatch.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DispatcherError {
    #[error("runtime dispatch failed: {0}")]
    Runtime(String),
    #[error("node execution failed ({class:?}, retryable={retryable}): {message}")]
    ExecutionFailure {
        class: FailureClass,
        retryable: bool,
        message: String,
    },
    #[error("durable wait: {0}")]
    Waiting(String),
    #[error("approval required: {0}")]
    ApprovalRequired(String),
    #[error("effect intent required: {0}")]
    EffectIntent(String),
}

/// Per-node dispatch context. The executor receives the run's resolved input,
/// any prior node outputs (keyed by node id), and the current iteration index
/// for `Map` / `Loop` nodes.
#[derive(Debug, Clone)]
pub struct NodeDispatchContext {
    /// Durable, validated workflow input; never used to select authority.
    pub run_input: serde_json::Value,
    /// Only selected upstream outputs, keyed by node id.
    pub node_outputs: HashMap<String, serde_json::Value>,
    /// Definition/version-authoritative workspace selected at admission.
    pub workspace_root: String,
    /// Source trust survives trigger admission. Untrusted trigger text is
    /// never upgraded to `WorkspaceTrusted` merely because it runs here.
    pub prompt_trust: rightkit_agent_engine_protocol::ContentTrust,
    /// Immutable, hash-bound context given to this attempt.
    pub manifest: ContextManifest,
    /// Compiled version plan; control nodes use it only via pure resolver.
    pub compiled_plan: CompiledPlan,
    /// Exact immutable workflow version governing this attempt.
    pub version_id: String,
    pub iteration_index: Option<u64>,
}

/// Async executor contract for provider calls, waits, & effects.
#[async_trait]
pub trait ExecuteNode: Send + Sync {
    async fn execute_node(
        &self,
        spec: &NodeSpec,
        ctx: &NodeDispatchContext,
    ) -> Result<NodeOutput, DispatcherError>;
}
