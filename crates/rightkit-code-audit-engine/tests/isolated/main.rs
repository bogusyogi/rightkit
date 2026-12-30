//! Suites that empty `PATH` and move the state root once for the whole binary.

#[cfg(unix)]
#[path = "../common/alone.rs"]
mod alone;
#[path = "../common/budget.rs"]
mod budget;
#[path = "../common/isolated_path.rs"]
mod isolated_path;
#[path = "../common/negative.rs"]
mod negative;
#[path = "../common/receipts.rs"]
mod receipts;

mod amendment_wiring;
mod android_lint_accuracy;
mod architecture_input_producer;
mod audit_applicability_and_lenses;
mod candidate_integrity;
mod code_evidence_producer;
mod execution_policy_enforcement;
mod host_owner;
mod journal_wiring;
mod lens_ingest;
mod native_legacy_cutover;
mod native_legacy_external_tool;
mod native_legacy_provider_equivalence;
mod native_legacy_report_source;
mod native_legacy_runtime_capture;
mod native_owner_admission;
mod native_reasoning_cutover;
mod native_runtime_provider_cutover;
mod p11d_quality;
mod production_wiring;
mod reasoning_packets;
mod runtime_boundary;
mod runtime_observation_evidence;
mod scaled_coverage;
mod security_packs;
mod security_pipeline_wiring;
mod suites_wired;
mod trivy_coverage_reconciliation;
mod trusted_git;
mod variant_followup;
mod wf_wf010;
mod xcode_target_accuracy;
