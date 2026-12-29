//! Shared types of the repository code graph: model, identity, API envelopes, contracts, analysis scope and evidence authority.
//!
//! Use it through `rightkit-repo-graph`, which re-exports these modules.


pub mod analysis_scope;
pub mod api;
pub mod confidence_tiers;
pub mod contracts;
pub mod evidence_authority;
pub mod git_command;
pub mod identity;
pub mod model;
pub mod qa_env;
pub mod security;
