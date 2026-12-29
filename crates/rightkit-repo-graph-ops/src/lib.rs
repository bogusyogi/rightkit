//! Operations of the repository code graph: rules, diagnostics delivery, certificates, hooks and incremental proof support.
//!
//! Use it through `rightkit-repo-graph`, which re-exports these modules.
#![allow(clippy::result_large_err)] // errors carry structured diagnostic context by design

/// Diagnostic line on stderr that can never panic. `eprintln!` panics when stderr is a closed pipe
/// (a resident outliving its supervisor, or a service with no console); in a watcher thread that
/// killed the thread and left Blueprint `watcher_unavailable` (#555). A failed write is dropped.
macro_rules! stderr_line {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}

use rightkit_repo_graph_types::{analysis_scope, api, evidence_authority, git_command, identity, model, security};
use rightkit_repo_graph_store::{delta_store, dirty_files, engine_support, freshness, freshness_receipt, graph_dir, memory, migrations, store, store_delta};
use rightkit_repo_graph_parse::{graph, resolver_order};
use rightkit_repo_graph_analysis::lib_redaction;

pub mod affected_tests;
pub mod agent_line;
pub mod base_snapshot;
pub mod bootstrap;
pub mod certificate;
pub mod certificate_issuer;
pub mod change_baseline;
pub mod change_delivery;
pub mod comment_claims;
pub mod conformance_verifier;
pub mod delivery_event;
pub mod diagnostic_problem;
pub mod diagnostic_store;
pub mod doc_truth;
pub mod edge_metrics;
pub mod embeddings_gate;
pub mod freshness_observation;
pub mod git_source_observation;
pub mod head_move;
pub mod hook;
pub mod html_map;
pub mod incremental_phase2;
pub mod iso_time;
pub mod lib_application_document_truth;
pub mod lib_application_errors;
pub mod lib_generated_docs;
pub mod lib_operations_doctor;
pub mod lib_operations_repair;
pub mod lib_operations_support_bundle;
pub mod lib_rules_baseline;
pub mod lib_rules_evaluate;
pub mod lib_rules_exceptions;
pub mod lib_rules_parser;
pub mod live_overlay;
pub mod one_shot_check;
pub mod orientation_evidence;
pub mod outcome_suite;
pub mod publication_policy;
pub mod rank5_edges;
pub mod receiver_binding;
pub mod reconcile_policy;
pub mod refresh_progress;
pub mod run_ledger;
pub mod scip_index;
pub mod sensor_adapters;
pub mod sensor_key;
pub mod sensor_scheduler;
pub mod shared_regression;
pub mod staged_refresh;
pub mod store_ops;
pub mod suppression_detect;
pub mod work_condition;
pub mod work_store;
