use crate::api::{lock_recover, now_iso, now_millis, BenchmarksCtx};
use crate::api::{LiveSession, SessionRuntimeOptions};
use crate::api_permissions::enforce_trusted_source_authority;
use crate::refused::Refused;
use async_trait::async_trait;
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Json,
    routing::{get, post},
    Router,
};
use rightkit_agent_coding_tools::SubagentSpawner;
use rightkit_agent_engine_protocol::TranscriptMessage;
use rightkit_agent_orchestration::coding::{
    evaluate_bakeoff, run_executed_bakeoff, to_membrane_comparison, ArtifactDigestVerifier,
    ArtifactRequirement, BakeoffError, BakeoffExecutor, BakeoffGateConfig, BakeoffGateDecision,
    BakeoffReport, Conductor, ConductorPlan, ContextClass, EvaluationTask, EvidencePolicy,
    EvidenceSource, ExecutionArtifact, ExecutionObservability, ExecutionRecord, ExecutionRequest,
    ExecutionTopology, ExecutorDescriptor, FailureKind, MembraneComparisonBindings, ReviewFinding,
    TaskIdentity, ToolCallTrace, VerificationContract, Worker, WorkerOutcome, WorkerResult,
    WorkerTask,
};
use serde::Deserialize;
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[path = "routes_openapi.rs"]
mod routes_openapi;
pub use routes_openapi::*;
#[path = "report_run.rs"]
mod report_run;
pub use report_run::*;
#[path = "terminal_bench.rs"]
mod terminal_bench;
pub use terminal_bench::*;
#[path = "compare_history.rs"]
mod compare_history;
pub use compare_history::*;
#[path = "executed_bakeoff.rs"]
mod executed_bakeoff;
pub(crate) use executed_bakeoff::*;
#[path = "corpus_bakeoff.rs"]
mod corpus_bakeoff;
use corpus_bakeoff::*;
#[path = "corpus_bakeoff_openapi.rs"]
mod corpus_bakeoff_openapi;
use corpus_bakeoff_openapi::*;
