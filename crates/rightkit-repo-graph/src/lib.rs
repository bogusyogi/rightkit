#![allow(clippy::result_large_err)] // errors carry structured diagnostic context by design, as in rightkit-agent-orchestration
//! Native Blueprint foundation and in-process service lifecycle.
//!
//! Blueprint is exposed as typed Rust modules. Resident ownership is provided
//! by [`service`]; bounded explicit work uses [`service::OneShotExecutor`]
//! without requiring resident ownership.

/// Diagnostic line on stderr that can never panic. `eprintln!` panics when stderr is a closed pipe
/// (a resident outliving its supervisor, or a service with no console); in a watcher thread that
/// killed the thread and left Blueprint `watcher_unavailable` (#555). A failed write is dropped.
macro_rules! stderr_line {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}

pub mod analysis_scope;
pub mod answer_label;
pub mod api;
pub mod cli;
pub mod contracts;
pub mod doc_claims;
pub mod doc_truth;
pub mod engine;
pub mod export;
pub mod findings;
mod framework_refresh;
pub mod freshness;
pub mod graph;
pub mod graph_dir;
pub mod hook;
pub mod html_map;
pub mod hybrid_task;
pub mod identity;
pub mod index;
mod indexed_read;
pub mod memory;
pub mod migrations;
pub mod model;
pub mod query;
mod refresh_progress;
mod refresh_view;
pub mod security;
pub mod service;
pub mod skeletonization;
pub mod skeletonization_extended;
pub mod store;
pub mod text_verbs;
pub mod watch;

pub use api::{
    BlueprintApi, BlueprintBounds, BlueprintError, BlueprintOperation, BlueprintRequest,
    BlueprintResponse, BlueprintWireRequest, BlueprintWireResponse, Bounds, CancellationToken,
    Deadline, FreshnessBinding, FreshnessState, GenerationBinding, GraphEdge, GraphNode,
    RequestContext,
};
pub use cli::{
    architecture_orientation, expand, manual_refresh, recall, run_one_shot, run_query, search,
    search_structural, status, status_all,
};
pub use engine::{native_blueprint_operation, NativeBlueprintOperation};
pub use export::{build_evidence_pack, execute_export, findings_to_sarif};
pub use findings::execute_findings;
pub use graph::GraphGeneration;
pub use model::{ImpactFrontierClass, Operation, RepositoryScope, RequestScope, PROTOCOL_VERSION};
pub use service::{
    execute_one_shot, BlueprintService, EventCollector, LifecycleEvent, LifecycleEventKind,
    LifecycleEventSink, LifecycleState, NativeService, OneShotExecutor, Readiness, ServiceConfig,
    ServiceError, ServiceLastError, ServiceStatus, Supervisor,
};
pub use skeletonization::{
    expand_region, expand_region_with, skeletonize, skeletonize_for_task,
    skeletonize_for_task_with, Region, SkeletonResult, SkeletonVariant, DEFAULT_SIZE_THRESHOLD,
};

/// Map a stable error code to lifecycle degradation without requiring callers
/// to parse implementation-specific error text.
pub fn lifecycle_state_for_error(error: &str) -> LifecycleState {
    let value = error.to_ascii_lowercase();
    if value.contains("hub_inactive") || value.contains("membrane_not_running") {
        return LifecycleState::HubInactive;
    }
    if value.contains("resident_owner_active") {
        return LifecycleState::ResidentOwnerActive;
    }
    if value.contains("watcher") || value.contains("snapshot") {
        return LifecycleState::WatcherUnavailable;
    }
    if value.contains("stale") {
        return LifecycleState::Stale;
    }
    if value.contains("not_started") || value.contains("not_configured") {
        return LifecycleState::NotConfigured;
    }
    LifecycleState::TransportUnavailable
}

pub mod dependency_dag;

pub mod merkle_ledger;

pub mod bm25_index;

pub mod entry_points;

pub mod freshness_receipt;

pub mod delta_store;
pub mod static_provider;

pub mod contract_registry;
pub mod conventions;
pub mod evidence_authority;
pub mod liveness;

pub mod architecture_model;
pub mod framework_intelligence;
mod git_command;
pub mod git_source_observation;

pub mod bootstrap;
pub mod confidence_tiers;
pub mod store_delta;

pub mod lib_redaction;
pub mod module_resolution;
pub mod recall_circuit;

pub mod lib_operations_doctor;
pub mod lib_operations_repair;
pub mod lib_operations_support_bundle;
pub mod lib_rules_evaluate;
pub mod lib_rules_parser;

pub mod analytics;
pub mod change_impact;
pub mod lib_application_document_truth;
pub mod lib_application_errors;
pub mod lib_application_federate;
pub mod lib_application_snapshots;
pub mod lib_findings_specifier;
pub mod lib_generated_docs;
pub mod orientation_projection;
pub mod orientation_sections;
pub mod process_projection;
pub mod reanchor;
pub mod signature_projection;
pub mod test_recommendation;

pub mod ast_structural_search;
pub mod portable_identity;
pub mod schema_extractors;
pub mod structural_intelligence;
pub mod token_budget;

pub mod providers;

pub mod architecture_views;
pub mod freshness_observation;
pub mod lib_cli_languages;
pub mod lib_cli_rules;
mod qa_env;

pub mod comment_claims;
pub mod conformance_verifier;
pub mod diagnostic_problem;
pub mod diagnostic_store;
pub mod dirty_files;
pub mod freshness_barrier;
pub mod graph_views;
pub mod hygiene;
pub mod incremental_phase2;
mod iso_time;
pub mod lib_rules_baseline;
pub mod lib_rules_exceptions;
pub mod live_overlay;
pub mod neighborhood;
pub mod one_shot_check;
pub mod orientation_evidence;
pub mod publication_policy;
pub mod run_ledger;
pub mod scope_grant;
pub mod sensor_adapters;
pub mod sensor_key;
pub mod sensor_scheduler;
pub mod store_ops;
pub mod traversal_cursor;
pub mod traverse_store;

// Blueprint package 02 (incremental proof).
pub mod answer_verify;
pub mod certificate;
pub mod file_structure;
pub mod head_move;
pub mod inventory_check;
pub mod reconcile_policy;
pub mod ref_rows;
pub mod resolver_order;
pub mod staged_refresh;
pub mod surface_hash;

// Blueprint package 05 (diagnostic delivery).
pub mod agent_line;
pub mod change_baseline;
pub mod change_delivery;
pub mod delivery_event;
pub mod shared_regression;
pub mod suppression_detect;
pub mod work_condition;
pub mod work_store;

// Blueprint package 07 (precise overlay, certificates, tests, gates).
pub mod affected_tests;
pub mod base_snapshot;
pub mod certificate_issuer;
pub mod edge_metrics;
pub mod embeddings_gate;
pub mod outcome_suite;
pub mod rank5_edges;
pub mod receiver_binding;
pub mod scip_index;
