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

pub mod cli;
pub mod engine;
mod indexed_read;
mod refresh_view;
pub mod service;
pub mod text_verbs;
pub mod watch;

// Modules that live in the sibling crates, at the paths they have always had here.
use rightkit_repo_graph_analysis::framework_refresh;
pub use rightkit_repo_graph_analysis::{
    analytics, architecture_model, architecture_views, ast_structural_search, bm25_index,
    change_impact, contract_registry, conventions, dependency_dag, doc_claims, entry_points,
    export, file_structure, findings, hybrid_task, lib_application_snapshots,
    lib_findings_specifier, lib_redaction, liveness, neighborhood, orientation_projection,
    orientation_sections, process_projection, query, reanchor, recall_circuit,
    signature_projection, surface_hash, test_recommendation, token_budget, traversal_cursor,
    traverse_store,
};
pub use rightkit_repo_graph_ops::{
    affected_tests, agent_line, base_snapshot, bootstrap, certificate, certificate_issuer,
    change_baseline, change_delivery, comment_claims, conformance_verifier, delivery_event,
    diagnostic_problem, diagnostic_store, doc_truth, edge_metrics, embeddings_gate,
    freshness_observation, git_source_observation, head_move, hook, html_map, incremental_phase2,
    lib_application_document_truth, lib_application_errors, lib_generated_docs,
    lib_operations_doctor, lib_operations_repair, lib_operations_support_bundle,
    lib_rules_baseline, lib_rules_evaluate, lib_rules_exceptions, lib_rules_parser, live_overlay,
    one_shot_check, orientation_evidence, outcome_suite, publication_policy, rank5_edges,
    receiver_binding, reconcile_policy, run_ledger, scip_index, sensor_adapters, sensor_key,
    sensor_scheduler, shared_regression, staged_refresh, store_ops, suppression_detect,
    work_condition, work_store,
};
use rightkit_repo_graph_ops::{iso_time, refresh_progress};
use rightkit_repo_graph_parse::denied;
pub use rightkit_repo_graph_parse::{
    framework_intelligence, graph, lib_cli_languages, module_resolution, portable_identity,
    providers, resolver_order, schema_extractors, skeletonization, skeletonization_extended,
    static_provider, structural_intelligence,
};
use rightkit_repo_graph_store::engine_support;
pub use rightkit_repo_graph_store::{
    answer_label, answer_verify, delta_store, dirty_files, freshness, freshness_receipt, graph_dir,
    index, inventory_check, memory, merkle_ledger, migrations, ref_rows, store, store_delta,
};
use rightkit_repo_graph_types::git_command;
pub use rightkit_repo_graph_types::{
    api, confidence_tiers, contracts, evidence_authority, identity, model, security,
};
pub mod analysis_scope {
    pub use rightkit_repo_graph_store::scope_report::scope_value;
    pub use rightkit_repo_graph_types::analysis_scope::*;
}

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

pub mod lib_application_federate;

pub mod lib_cli_rules;

pub mod freshness_barrier;
pub mod graph_views;
pub mod hygiene;
pub mod scope_grant;
