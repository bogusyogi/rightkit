//! Persistence layer of the repository code graph: SQLite store, migrations, deltas, freshness and graph directories.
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

use rightkit_repo_graph_types::{analysis_scope, api, git_command, identity, model};
use rightkit_repo_graph_parse::{graph, lib_cli_languages};

pub mod answer_label;
pub mod answer_verify;
pub mod delta_store;
pub mod dirty_files;
pub mod engine_support;
pub mod freshness;
pub mod freshness_receipt;
pub mod graph_dir;
pub mod index;
pub mod inventory_check;
pub mod memory;
pub mod merkle_ledger;
pub mod migrations;
pub mod ref_rows;
pub mod scope_report;
pub mod store;
pub mod store_delta;
