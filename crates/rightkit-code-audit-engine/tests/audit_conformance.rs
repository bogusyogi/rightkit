#![forbid(unsafe_code)]
//! Audit conformance cases for the finalize gate and the provider registry
//! validation. Cases that only grep source text, and cases that finalize's own
//! unit tests already pin, are not restored here.

use rightkit_code_audit_engine::wf_port::wf010::provider_registry::{
    validate_provider_registry, RegistryValidationError,
};
use rightkit_code_audit_engine::wf_port::wf064::finalize::finalize_audit;
use serde_json::{json, Value};

fn base_facts(checks: Value) -> Value {
    json!({
        "incomplete": false,
        "out_dir": std::env::temp_dir().join("legion-audit-conformance"),
        "checks": checks,
        "provider_reconciliation": {
            "providerResults": [],
            "missingChecks": [], "unplannedChecks": [], "denominatorMismatches": [],
            "unresolvedCoverage": [], "missingRuntimeProviders": [],
        },
        "plan": { "coverageGaps": [] },
        "network_policy": { "mode": "deny" },
        "plan_binding_verification": { "valid": true },
    })
}

// --- Case 2: Execution status — failing command produces fail verdict ---
#[test]
fn case_2_execution_status_failing_command_fails_gate() {
    let facts = base_facts(json!([
        { "check": "types", "status": "ran", "execution_status": "ran", "verdict": "pass" },
        { "check": "lint", "status": "ran", "execution_status": "ran", "verdict": "fail", "exit_code": 1 },
    ]));

    let report = finalize_audit(
        &facts,
        &json!({ "candidates": [] }),
        &json!({ "complete": true, "verdicts": [] }),
    );

    assert_eq!(
        report["gates"]["deterministic_checks"], "unproven",
        "deterministic_checks gate must fail on a failing verdict"
    );
    assert_eq!(
        report["audit_status"], "fail",
        "audit_status must be fail when a command fails"
    );
}

// --- Case 6: Discovery authority — Blueprint owns classification ---
#[test]
fn case_6_discovery_authority_blueprint_owns_classification() {
    let empty_registry =
        json!({ "schemaVersion": 1, "kind": "audit-provider-registry", "discoveryOwner": "reasoning", "providers": [], "coverageFamilies": [] });
    assert_eq!(
        validate_provider_registry(&empty_registry),
        Err(RegistryValidationError::BadDiscoveryOwner),
        "registry validation must reject a discoveryOwner other than blueprint"
    );
}
