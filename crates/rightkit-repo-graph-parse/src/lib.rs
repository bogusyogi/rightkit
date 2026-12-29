//! Parsing layer of the repository code graph: tree-sitter extraction, module resolution, language providers and skeletonization.
//!
//! Use it through `rightkit-repo-graph`, which re-exports these modules.
#![allow(clippy::result_large_err)] // errors carry structured diagnostic context by design

use rightkit_repo_graph_types::{analysis_scope, api, confidence_tiers, evidence_authority, identity, model, qa_env, security};

pub mod denied;
pub mod framework_intelligence;
pub mod graph;
pub mod lib_cli_languages;
pub mod module_resolution;
pub mod portable_identity;
pub mod providers;
pub mod resolver_order;
pub mod schema_extractors;
pub mod skeletonization;
pub mod skeletonization_extended;
pub mod static_provider;
pub mod structural_intelligence;
