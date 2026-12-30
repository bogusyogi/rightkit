#![forbid(unsafe_code)]

pub mod quality_observation;

pub mod amendment;
pub mod artifact_evidence;
pub mod assurance;
pub mod continuation;
mod dag;
pub mod debt;
pub mod dependency_inventory;
pub mod domain_contract;
mod error;
pub mod evidence_issuers;
mod execution;
pub mod execution_policy;
pub mod finding_history;
pub mod graph_context;
pub mod host_owner;
mod integrity;
mod inventory;
pub mod journal;
pub mod metrics;
pub mod native_providers;
pub mod next;
mod normalize;
pub mod owner_admission;
pub mod p12_pipeline;
mod plan;
pub mod profiles;
mod report;
pub mod resume;
pub mod review_runtime;
pub mod runtime_obligations;
pub mod scheduler;
pub mod scope;
pub mod snapshot;
pub mod source_cache;
mod trusted_git;
mod verify;
pub mod wf_port;
mod worktree;

pub use dag::topological;
pub use dag::{
    topological_with_artifacts, EdgeKind, ExecutionState, Objective, ObjectiveEdge, ObjectiveGraph,
    ObjectiveStatus, Observation, ProofState as ObjectiveProofState, FROZEN_FACT_SOURCES,
};
pub use error::AuditError;
pub use execution::{
    execute, execute_scheduled, execute_with_cancellation, execute_with_cancellation_scheduled,
    ExecutionContext, ExecutionReport, FallbackRecord, ProofState, ProviderExecution,
    ProviderExecutor, ProviderRecord, RunState,
};
pub use integrity::{
    canonical_bytes, digest, host_plan_key_dir, new_plan_key, new_run_id, plan_digest, plan_key_id,
    plan_signing_key_for_run, resolve_plan_key, sign, store_host_plan_key, verify,
    PlanKeyResolution, PlanKeySource,
};
pub use inventory::{
    FilesystemInventorySource, InventoryDenominator, InventoryEntry, InventoryEnvelope,
    InventorySnapshot, InventorySource,
};
pub use native_providers::NativeProviderRegistry;
pub use normalize::{
    normalize, normalize_all, replay_differences, replay_digest, replay_normalize,
};
pub use plan::{
    AuditPlan, AuditProvider, AuthorityMode, Engagement, EngagementAuthority, EngagementScope,
    FrozenPlan, ProviderKind, StopConditions, ENGAGEMENT_BOUND, FOLLOWUP_RUNS_BOUND, LINEAGE_BOUND,
    OBJECTIVE_GRAPH_BOUND, PLAN_SCHEMA_V1, PLAN_SCHEMA_V2,
};
pub use report::{canonical_report, canonical_report_assured, lift_report_v2, project_assurance};
pub use verify::{
    parse_effect_artifact_ref, read_effect_artifact, replay_run_value,
    validate_effect_artifact_path, verify_assurance, verify_binding, verify_execution,
    verify_source_diagnostic, DETAILS_ARTIFACT_REF_KEYS, REPLAY_RUN_FILES,
};
pub use worktree::{cleanup, create, WorktreeEffect, WorktreeReceipt};

#[cfg(test)]
pub(crate) mod test_path {
    // Unit tests that look tools up on `PATH` find nothing foreign: it is one empty folder,
    // set once for the test binary and never restored. Git is found at its system location.
    pub(crate) fn set() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let empty =
                std::env::temp_dir().join(format!("legion-lib-path-{}", std::process::id()));
            std::fs::create_dir_all(&empty).unwrap();
            std::env::set_var("PATH", empty);
            let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
            std::env::set_var("GIT_CONFIG_GLOBAL", null);
            std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        });
    }
}

#[cfg(test)]
mod scanner_registry_parity {
    use crate::native_providers::security::scanners::{selector, tool_for, TOOLS};

    #[test]
    fn defaults_match_registry_selection_authority() {
        let registry: serde_json::Value =
            serde_json::from_str(include_str!("../data/registry/providers.json")).unwrap();
        for tool in TOOLS {
            let id = format!("security.scanner-{tool}");
            let provider = registry["providers"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["id"] == id)
                .unwrap();
            assert_eq!(provider["selector"], selector(tool));
            assert_eq!(tool_for(&id), Some(*tool));
        }
    }
}

#[cfg(test)]
mod provider_id_parity {
    use crate::wf_port::wf064::finalize::{RUNTIME_PROVIDER_ID, VISUAL_PROVIDER_ID};

    #[test]
    fn workflow_port_provider_ids_match_the_registry() {
        assert_eq!(
            VISUAL_PROVIDER_ID,
            crate::native_providers::legacy::visual::VISUAL_PROVIDER_ID
        );
        let spec = crate::native_providers::legacy_checks::spec(RUNTIME_PROVIDER_ID)
            .expect("runtime provider is declared");
        assert_eq!(spec.provider_id, RUNTIME_PROVIDER_ID);
    }
}
