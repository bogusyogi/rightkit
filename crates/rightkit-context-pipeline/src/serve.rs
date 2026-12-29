use crate::catalog::ContextCatalog;
use crate::memdb::MemDb;
use crate::scope::{normalize_scope, scope_chain};
use crate::store::{
    ExternalLifecycleStage, MemoryBatchError, MemoryBatchRequest, MemoryEventContext,
    MemoryLifecycleInputV1, MemoryLifecycleOperationV1, MemoryStore, VerifiedMemoryActor,
};
use rightkit_context_federation::deadline::Deadline;
pub use rightkit_context_ledger::serve::*;
use rightkit_fs::digest::sha256_bytes;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

mod requests;
pub use requests::inherited_push_control;
pub use resident_run::run_resident;
pub use run_entry::run;

thread_local! {
    pub static INHERITED_PUSH_CONTROL: std::cell::RefCell<Option<PushRequestControl>> =
        const { std::cell::RefCell::new(None) };
}
