//! One program for the tests that all empty PATH for their process; a test that needs a real tool belongs in ../integration.
#[path = "../common/isolated_path.rs"]
mod isolated_path;
#[path = "../common/negative.rs"]
mod negative;

mod amendment_wiring;
mod android_lint_accuracy;
mod architecture_input_producer;
mod audit_applicability_and_lenses;
mod candidate_integrity;
mod code_evidence_producer;
mod execution_policy_enforcement;
mod host_owner;
mod journal_wiring;
mod native_legacy_cutover;
mod native_legacy_external_tool;
mod native_legacy_provider_equivalence;
mod native_legacy_report_source;
mod native_owner_admission;
mod native_reasoning_cutover;
mod native_runtime_provider_cutover;
mod p11d_quality;
mod production_wiring;
mod runtime_observation_evidence;
mod security_packs;
mod security_pipeline_wiring;
mod suites_wired;
mod trivy_coverage_reconciliation;
mod wf_wf010;
mod xcode_target_accuracy;
