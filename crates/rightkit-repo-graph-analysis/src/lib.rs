//! Read side of the repository code graph: queries, traversal, ranking, architecture views and findings.
//!
//! Use it through `rightkit-repo-graph`, which re-exports these modules.
#![allow(clippy::result_large_err)] // errors carry structured diagnostic context by design

use rightkit_repo_graph_types::{api, confidence_tiers, contracts, evidence_authority, git_command, identity, model, qa_env, security};
use rightkit_repo_graph_store::{delta_store, engine_support, graph_dir, memory, store};
use rightkit_repo_graph_parse::{framework_intelligence, graph, portable_identity, static_provider, structural_intelligence};

pub mod analytics;
pub mod architecture_model;
pub mod architecture_views;
pub mod ast_structural_search;
pub mod bm25_index;
pub mod change_impact;
pub mod contract_registry;
pub mod conventions;
pub mod dependency_dag;
pub mod doc_claims;
pub mod entry_points;
pub mod export;
pub mod file_structure;
pub mod findings;
pub mod framework_refresh;
pub mod hybrid_task;
pub mod lib_application_snapshots;
pub mod lib_findings_specifier;
pub mod lib_redaction;
pub mod liveness;
pub mod neighborhood;
pub mod orientation_projection;
pub mod orientation_sections;
pub mod process_projection;
pub mod query;
pub mod reanchor;
pub mod recall_circuit;
pub mod signature_projection;
pub mod surface_hash;
pub mod test_recommendation;
pub mod token_budget;
pub mod traversal_cursor;
pub mod traverse_store;
