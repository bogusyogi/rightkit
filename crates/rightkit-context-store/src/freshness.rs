//! One content-free freshness verdict for every Membrane consumer.
//!
//! The evaluator uses an epoch sandwich: snapshot/skills epoch A, bounded overlay
//! evidence, then epoch B. A verdict is returned only when
//! both epochs match. This prevents callers from observing a commit, Blueprint
//! reindex, or skills ingest assembled from different moments in time.

use crate::digest::digest_bytes;
use crate::MemoryStore;
use rightkit_fs::digest::Sha256Hasher;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug)]
pub struct CommittedWrite {
    pub id: String,
    pub body: String,
    pub keywords: Vec<String>,
    pub scope: rightkit_memory_store::scope::RowScopeV1,
    pub revision: u64,
}

static COMMITTED_WRITES: OnceLock<Mutex<Vec<CommittedWrite>>> = OnceLock::new();
pub static COMMITTED_REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn committed_writes() -> std::sync::MutexGuard<'static, Vec<CommittedWrite>> {
    COMMITTED_WRITES
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn record_committed_write(
    id: &str,
    body: &str,
    keywords: &[String],
    scope: rightkit_memory_store::scope::RowScopeV1,
) -> u64 {
    let revision = COMMITTED_REVISION.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let mut writes = committed_writes();
    writes.retain(|write| write.id != id);
    writes.push(CommittedWrite {
        id: id.to_owned(),
        body: body.to_owned(),
        keywords: keywords.to_vec(),
        scope,
        revision,
    });
    revision
}

pub fn forget_committed_write(id: &str) {
    committed_writes().retain(|write| write.id != id);
}
