//! The read-only worker's operations over this computer: `status`, `processes` and `scan`, each
//! held under its limits.

use rightkit_disk_cleanup::scan::{ScanAnswer, ScanBounds, DEPTH_LIMIT, ENTRY_LIMIT};
use rightkit_system_monitor::cli::{self as monitor, ProcessAnswer};
use serde_json::Value;

use crate::read_worker::{self, Fit, Operations};
use crate::JobResult;

/// The most process rows one answer holds.
pub const MAX_PROCESS_ROWS: usize = 5000;
/// The most folders one scan may start from.
pub const MAX_SCAN_ROOTS: usize = 64;

/// The operations, answering with the app's `schema_version`.
pub fn operations(schema_version: u32) -> Operations {
    Box::new(move |method: &str, params: &Value, fit: Fit| {
        operate(schema_version, method, params, fit)
    })
}

fn operate(schema_version: u32, method: &str, params: &Value, fit: Fit) -> JobResult<Value> {
    match method {
        "status" => {
            monitor::check_status_arguments(params).map_err(read_worker::invalid)?;
            fit.plain(monitor::status_data(schema_version).map_err(read_worker::internal)?)
        }
        "processes" => {
            let mut answer =
                ProcessAnswer::sample(params, MAX_PROCESS_ROWS).map_err(read_worker::invalid)?;
            fit.halving(answer.len(), |keep| {
                answer
                    .answer(schema_version, keep)
                    .map_err(read_worker::internal)
            })
        }
        "scan" => {
            let bounds = ScanBounds {
                max_roots: MAX_SCAN_ROOTS,
                max_depth: DEPTH_LIMIT,
                max_entries: ENTRY_LIMIT,
            };
            let mut answer = ScanAnswer::scan(params, bounds).map_err(read_worker::invalid)?;
            fit.halving(answer.len(), |keep| {
                answer.answer(keep).map_err(read_worker::internal)
            })
        }
        other => Err(read_worker::unsupported(other)),
    }
}
