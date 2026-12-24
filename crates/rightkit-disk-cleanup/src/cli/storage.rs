//! The storage commands that ask the engine more than once: a bounded scan and the saved scan's
//! summary. The app reaches its engine and owns every word it prints beyond the receipts.

use std::time::Duration;

use rightkit_app_cli::engine::{self, Failure};
use rightkit_app_cli::text::age_text;
use serde_json::{Value, json};

use crate::scan_summary::{SummaryWords, scan_summary};

/// The methods and waits of a scan asked for from the command line.
pub struct ScanCall<'a> {
    /// The name a failed write to stdout is reported under.
    pub label: &'a str,
    pub method: &'a str,
    pub status_method: &'a str,
    pub wait: Duration,
    pub status_wait: Duration,
    /// What the `running` receipt says, when the scan outlasts `wait`.
    pub running_reason: &'a str,
}

/// Runs a scan and prints its receipt. A scan with no answer in time is `running` when the engine
/// still says it is, else `unknown`. The error is the exit code.
pub fn refresh(
    scan: &ScanCall<'_>,
    machine: bool,
    params: Value,
    yes: bool,
    call: impl Fn(&str, Value, Duration) -> Result<Value, Failure>,
) -> Result<(), u8> {
    let ScanCall { label, method, .. } = *scan;
    if !yes {
        engine::dry_run(label, machine, method, params);
        return Ok(());
    }
    match call(method, params, scan.wait) {
        Ok(answer) => {
            engine::print_receipt(
                label,
                machine,
                method,
                "done",
                "done",
                json!({"result": answer}),
            );
            Ok(())
        }
        Err(Failure::Unknown(message)) => {
            let running = call(scan.status_method, json!({}), scan.status_wait)
                .ok()
                .and_then(|status| status["running"].as_bool())
                .unwrap_or(false);
            if !running {
                return Err(engine::failed(
                    label,
                    machine,
                    method,
                    Failure::Unknown(message),
                ));
            }
            engine::print_receipt(
                label,
                machine,
                method,
                "running",
                scan.running_reason,
                json!({"waited_seconds": scan.wait.as_secs()}),
            );
            Err(engine::UNKNOWN_EXIT)
        }
        Err(failure) => Err(engine::failed(label, machine, method, failure)),
    }
}

/// The saved scan in one object, from the answers of `methods` (scan status, saved scan, growth).
/// The growth read may fail without failing the summary.
pub fn summary<E>(
    methods: [&str; 3],
    top: usize,
    words: &SummaryWords<'_>,
    call: impl Fn(&str) -> Result<Value, E>,
    quiet: impl FnOnce(&str) -> Option<Value>,
) -> Result<Value, E> {
    let [status_method, saved_method, growth_method] = methods;
    let status = call(status_method)?;
    let saved = call(saved_method)?;
    let growth = quiet(growth_method);
    Ok(scan_summary(
        &status,
        &saved,
        growth.as_ref(),
        top,
        words,
        age_text,
    ))
}
