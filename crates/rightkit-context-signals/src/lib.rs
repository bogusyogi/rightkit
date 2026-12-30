//! rightkit-context-signals: a layer of `rightkit-context-runtime`; use it through that crate.

/// Diagnostic line on stderr that can never panic. `eprintln!` panics when stderr is a closed pipe
/// (a resident outliving its supervisor, or a service with no console); in a watcher thread that
/// killed the thread and left Blueprint `watcher_unavailable` (#555). A failed write is dropped.
macro_rules! stderr_line {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}

pub mod adapt;
pub mod adapt_efficiency;
pub use rightkit_context_ledger::authorization;
pub mod background_review;
pub mod background_review_input;
pub mod blueprint_delivery;
pub mod blueprint_documents;
pub mod blueprint_one_shot;
pub mod blueprint_reads;
pub mod blueprint_wire;
pub use rightkit_context_ledger::catalog;
pub use rightkit_context_ledger::checkpoint;
pub use rightkit_context_pipeline::cache_prefix;
pub mod cli;
pub use rightkit_context_ledger::cortex_lifecycle;
pub use rightkit_context_pipeline::code_batch;
pub use rightkit_context_store::digest;
pub use rightkit_context_store::feedback;
pub mod freshness;
pub mod graph_health;
pub use rightkit_context_ledger::ledger;
pub use rightkit_context_pipeline::hook;
pub use rightkit_context_store::lifecycle_log;
pub use rightkit_context_store::markdown;
pub use rightkit_context_store::memory_provenance;
pub mod memory_review;
pub use rightkit_context_ledger::outside_path;
pub use rightkit_context_ledger::provenance;
pub use rightkit_context_pipeline::pull;
pub use rightkit_context_pipeline::receipt;
pub use rightkit_context_pipeline::runtime_receipt;
pub use rightkit_context_store::paths;
pub use rightkit_context_store::qa_env;
pub use rightkit_context_store::release_identity;
pub use rightkit_context_store::resident_model;
pub use rightkit_context_store::review_guard;
pub mod sensor_compile_control;
pub mod sensor_hub;
pub mod sensor_lsp;
pub mod sensor_one_shot;
pub mod sensor_parse;
pub mod sensor_program;
pub mod sensor_supervisor;
pub use provenance::{
    capture_working_tree, observe, record_provenance, ProvenanceError, ProvenanceRowV1,
    WorkingTreeSnapshotV1, PROVENANCE_ROW_SCHEMA_VERSION, WORKING_TREE_SNAPSHOT_SCHEMA_VERSION,
};
/// Legacy source-compatible alias for reduction APIs now owned by Pull.
#[doc(hidden)]
pub use pull as push;
pub use rightkit_context_pipeline::serve;
pub use rightkit_context_pipeline::service;
pub use rightkit_context_pipeline::source_resolution;
pub use rightkit_context_store::store;
pub use rightkit_context_store::wake;
pub use rightkit_memory_store::db::{record_observable_event, StoreError};
pub use rightkit_memory_store::{context_telemetry, installation_identity, memdb, scope, time};

pub use authorization::{
    authorize as authorize_native_request, intersect_authority, permits_level, AuthorityLevel,
    AuthorizationDecisionV1, AuthorizationDenial, AuthorizationGate, InstallationRegistryV1,
    RepositoryBindingV1, AUTHORIZATION_REQUEST_SCHEMA_VERSION, INSTALLATION_AUTHORITY_LEVEL,
};

pub use background_review::{
    execute_background_review, BackgroundReviewCompletion, BackgroundReviewDecision,
    BackgroundReviewLearner, BackgroundReviewLearnerResult, BackgroundReviewObservationSink,
    BackgroundReviewProducer, BackgroundReviewProduction, BackgroundReviewProposalSink,
    BackgroundReviewScheduler, BackgroundReviewSinkError, JsonlBackgroundReviewObservationSink,
    NoSemanticReviewLearner, DEFAULT_CONFIG_RELATIVE_PATH, DEFAULT_OBSERVATIONS_RELATIVE_PATH,
    MAX_ATTEMPTS, MAX_OBSERVATION_BATCH, MAX_OBSERVATION_FILE_BYTES, MAX_OBSERVATION_RECORD_BYTES,
};

pub use checkpoint::{
    CheckpointError, CheckpointSourceRefV1, CheckpointSourceResolutionV1, CheckpointV1,
};
pub use paths::{cache_root, PRODUCT_DIR_NAME};
pub use rightkit_memory_store::MemDb;
pub use rightkit_memory_store::{
    TemporalFact, TemporalFactQuery, TemporalFactReceipt, TemporalFactStore, TemporalTransition,
};
pub use scope::{
    normalize_scope, path_to_scope, scope_chain, ScopeDescriptorError, ScopeDescriptorV1,
};
pub use store::{
    ApprovedProposalAdmissionV1, CortexBackupLinkV1, CortexBackupRowV1, CortexBackupV1,
    MemoryEventContext, MemoryLifecycleError, MemoryLifecycleEventV1, MemoryLifecycleInputV1,
    MemoryLifecycleKind, MemoryLifecycleOperation, MemoryLifecycleOperationV1,
    MemoryLifecycleReceiptV1, MemoryPriorityError, MemoryStore, RecallResult, VerifiedMemoryActor,
};

pub mod adapt_service;

pub mod adapt_observations;
