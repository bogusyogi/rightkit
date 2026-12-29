//! REST endpoints for the autonomous workflow control plane (WP-09 / ADR-0021).
//!
//! Every handler enforces the workflow feature gate and emits
//! [`WorkflowApiError`] on rejection. State-changing endpoints call the
//! harness (WP-03) and let it write through the journal writer; routes
//! never mutate `workflow_*` rows directly.
//!
//! Reads project durable workflow storage. Lifecycle writes are reduced and
//! committed through the command coordinator; SSE replays durable journal
//! rows with stable ids.

#![forbid(unsafe_code)]

use std::{collections::VecDeque, path::PathBuf, sync::Arc, time::Duration};

use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    response::sse::{Event, KeepAlive, Sse},
    routing::{get, post},
    Json, Router,
};
use futures_util::stream::{self, Stream};
use serde_json::{json, Value};
use std::convert::Infallible;

use rightkit_agent_engine_api_workflows::route_types::{
    CreateOptimizationRequest, CreateRequest, ImportRequest, ImportReviewRequest,
    McpTaskUpdateRequest, MonitoringRequest, PageQuery, PromoteOptimizationRequest, StartRequest,
    TriggerPatch, TriggerRequest,
};
pub(crate) use rightkit_agent_engine_api_workflows::{
    LegacyTriggerDelivery, LegacyWorkflowAdmission,
};
use rightkit_agent_engine_storage::{
    HmacAdmittedTriggerEnvelope, JournalAppend, ProjectionUpdate, TriggerRunAdmission,
    WorkflowCommandRow, WorkflowDefinitionWriter, WorkflowOccurrenceRow, WorkflowQueueRow,
    WorkflowRepository, WorkflowRunRow, WorkflowTriggerArtifactPut, WorkflowTriggerArtifactStore,
    WorkflowTriggerEventRow, WorkflowTriggerRawArtifactRow, WorkflowTriggerRawArtifactWrite,
    WorkflowTriggerWriter,
};
use rightkit_workflow::control_plane::{
    clock::{Clock, SystemClock},
    compiler::{compile, parse_authoring_json, parse_json, validate_source_authority},
    domain::CompilerOutcome,
    domain::{run_id, workflow_id, workflow_version_id, LifecyclePhase, LifecycleState, Revision},
    prelude::{DedupeStrategy, MisfirePolicy, OccurrencePolicy, OverlapPolicy},
    reducer::{
        ApprovalDecisionKind, Command, CommandKind, NodeCommand, NodeLifecycleState, NodePhase,
    },
    trigger::DstResolutionPolicy,
};

use crate::api::DaemonState;

use super::error::WorkflowApiError;
use super::openapi::openapi_v1_schema;
use super::state::WorkflowApiState;

#[path = "routes/local_trigger_artifact_store.rs"]
mod local_trigger_artifact_store;
pub use local_trigger_artifact_store::*;

#[path = "routes/admit_occurrence.rs"]
mod admit_occurrence;
pub(crate) use admit_occurrence::*;
