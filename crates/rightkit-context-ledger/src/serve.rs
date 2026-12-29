//! Membrane resident: the process `membrane serve` (stdin held open by the host app) runs for as
//! long as the host app runs.
//!
//! `run_resident` is the entry and owns the lifecycle. It starts the stdin-closed parent watch and
//! stop-signal watchers, takes the owner lock through `service::start_resident_engine`
//! (before any store opens; losing it is `ResidentExit::AlreadyServing`), then `run` opens
//! the stores, starts background review, binds the owner-only endpoint through
//! `service::start_endpoint`, publishes `resident.json` and serves until asked to stop.
//! Watchers, Blueprint refresh and indexers run for as long as the process does.
//!
//! The `(method, url, body) -> (status, body)` table in `route` is the memory, planner,
//! push and freshness logic behind `explicit_memory_response`; the
//! endpoint's ops (`pull`, `push`, `blueprint`, `status`, `hook`) are answered in `service`.

use crate::catalog::ContextCatalog;
use crate::memdb::MemDb;
use crate::scope::{normalize_scope, scope_chain};
use crate::store::{
    ExternalLifecycleStage, MemoryBatchError, MemoryBatchRequest, MemoryEventContext,
    MemoryLifecycleInputV1, MemoryLifecycleOperationV1, MemoryStore, VerifiedMemoryActor,
};
pub use resident_run::run_resident;
use rightkit_context_federation::deadline::Deadline;
use rightkit_fs::digest::sha256_bytes;
pub use run_entry::run;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// Existing request-owned control passed into Push by the transport integrator.
/// Serve owns request lifetime; Push only observes this control.
#[derive(Clone)]
pub struct PushRequestControl {
    pub deadline: Deadline,
    pub cancellation: CancellationToken,
}
