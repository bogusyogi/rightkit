//! Membrane runtime — one implementation surface for Pull, Cortex, Blueprint,
//! Ledger, and Adapt, served to one-shot callers in process and to the resident
//! through its owner-only endpoint. Cortex durable storage remains isolated from Pull
//! acquisition and reduction.

/// Diagnostic line on stderr that can never panic. `eprintln!` panics when stderr is a closed pipe
/// (a resident outliving its supervisor, or a service with no console); in a watcher thread that
/// killed the thread and left Blueprint `watcher_unavailable` (#555). A failed write is dropped.
macro_rules! stderr_line {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}
pub use rightkit_context_ledger::authorization;
pub use rightkit_context_ledger::catalog;
pub use rightkit_context_ledger::checkpoint;
pub use rightkit_context_pipeline::cache_prefix;
pub use rightkit_context_signals::adapt;
pub use rightkit_context_signals::adapt_efficiency;
pub use rightkit_context_signals::background_review;
pub use rightkit_context_signals::background_review_input;
pub use rightkit_context_signals::blueprint_delivery;
pub use rightkit_context_signals::blueprint_documents;
use rightkit_context_signals::blueprint_one_shot;
pub use rightkit_context_signals::blueprint_reads;
pub use rightkit_context_signals::blueprint_wire;
pub mod cli;
pub use rightkit_context_pipeline::code_batch;
pub mod cortex_key;
pub use rightkit_context_ledger::cortex_lifecycle;
pub use rightkit_context_store::digest;
pub mod doctor;
pub use rightkit_context_signals::freshness;
pub use rightkit_context_signals::graph_health;
pub use rightkit_context_store::feedback;
pub mod hook;
pub mod installation_manifest;
pub use rightkit_context_ledger::ledger;
pub use rightkit_context_store::lifecycle_log;
pub use rightkit_context_store::markdown;
pub use rightkit_context_store::memory_provenance;
pub mod memory_provider;
use rightkit_context_ledger::outside_path;
pub use rightkit_context_ledger::provenance;
pub use rightkit_context_pipeline::pull;
pub use rightkit_context_signals::memory_review;
pub use rightkit_context_store::paths;
pub use rightkit_context_store::qa_env;
pub mod receipt;
pub use rightkit_context_store::release_identity;
pub use rightkit_context_store::resident_model;
pub use rightkit_context_store::review_guard;
pub mod run_history;
pub mod runtime_receipt;
pub mod scratchpad;
pub use rightkit_context_signals::sensor_compile_control;
pub use rightkit_context_signals::sensor_hub;
use rightkit_context_signals::sensor_lsp;
pub use rightkit_context_signals::sensor_one_shot;
pub use rightkit_context_signals::sensor_parse;
use rightkit_context_signals::sensor_program;
pub use rightkit_context_signals::sensor_supervisor;
pub mod serve;
pub mod service;
pub use provenance::{
    capture_working_tree, observe, record_provenance, ProvenanceError, ProvenanceRowV1,
    WorkingTreeSnapshotV1, PROVENANCE_ROW_SCHEMA_VERSION, WORKING_TREE_SNAPSHOT_SCHEMA_VERSION,
};
/// Legacy source-compatible alias for reduction APIs now owned by Pull.
#[doc(hidden)]
pub use pull as push;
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
pub use rightkit_context_signals::adapt_observations;
pub use rightkit_context_signals::adapt_service;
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
