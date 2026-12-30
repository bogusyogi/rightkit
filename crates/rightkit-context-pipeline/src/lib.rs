//! rightkit-context-pipeline: a layer of `rightkit-context-runtime`; use it through that crate.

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
pub use rightkit_context_store::background_review;
pub mod blueprint_one_shot;
pub mod cache_prefix;
pub use rightkit_context_ledger::catalog;
pub use rightkit_context_ledger::checkpoint;
pub mod cli;
pub mod code_batch;
pub use rightkit_context_ledger::cortex_lifecycle;
pub use rightkit_context_store::digest;
pub use rightkit_context_store::feedback;
pub mod freshness;
pub mod hook;
pub use rightkit_context_ledger::ledger;
pub use rightkit_context_ledger::outside_path;
pub use rightkit_context_ledger::provenance;
pub use rightkit_context_store::lifecycle_log;
pub use rightkit_context_store::markdown;
pub use rightkit_context_store::memory_provenance;
pub use rightkit_context_store::paths;
pub mod pull;
pub use rightkit_context_store::qa_env;
pub mod receipt;
pub use rightkit_context_store::release_identity;
pub use rightkit_context_store::resident_model;
pub use rightkit_context_store::review_guard;
pub mod runtime_receipt;
pub mod serve;
pub mod service;
pub mod source_resolution;
pub use provenance::{
    capture_working_tree, observe, record_provenance, ProvenanceError, ProvenanceRowV1,
    WorkingTreeSnapshotV1, PROVENANCE_ROW_SCHEMA_VERSION, WORKING_TREE_SNAPSHOT_SCHEMA_VERSION,
};
/// Legacy source-compatible alias for reduction APIs now owned by Pull.
#[doc(hidden)]
pub use pull as push;
pub use rightkit_context_store::store;
pub use rightkit_context_store::wake;
pub use rightkit_memory_store::db::{record_observable_event, StoreError};
pub use rightkit_memory_store::{context_telemetry, installation_identity, memdb, scope, time};

pub use authorization::{
    authorize as authorize_native_request, intersect_authority, permits_level, AuthorityLevel,
    AuthorizationDecisionV1, AuthorizationDenial, AuthorizationGate, InstallationRegistryV1,
    RepositoryBindingV1, AUTHORIZATION_REQUEST_SCHEMA_VERSION, INSTALLATION_AUTHORITY_LEVEL,
};

pub use checkpoint::{
    CheckpointError, CheckpointSourceRefV1, CheckpointSourceResolutionV1, CheckpointV1,
};
pub use paths::{cache_root, PRODUCT_DIR_NAME};
pub use rightkit_context_store::adapt_service;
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
