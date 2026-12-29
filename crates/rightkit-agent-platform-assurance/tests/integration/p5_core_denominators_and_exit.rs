//! Integration tests for denominator reconciliation and exit codes.

use rightkit_agent_platform_assurance::p5_core::{
    exit_code_for_report, reconcile_denominator, Exit, ExitReport,
};

#[test]
fn reconcile_denominator_reports_missing_ids() {
    let result = reconcile_denominator(vec!["alpha", "beta", "gamma"], vec!["beta"]);
    assert_eq!(result.missing, vec!["alpha", "gamma"]);
}

#[test]
fn exit_code_for_report_prioritizes_integrity_over_pass() {
    let report = ExitReport {
        integrity_valid: Some(false),
        audit_status: Some("pass".to_string()),
        ..Default::default()
    };
    assert_eq!(exit_code_for_report(&report), Exit::Integrity);
}
