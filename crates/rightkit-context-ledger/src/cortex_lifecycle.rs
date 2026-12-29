//! Checkpoint promotion, above the store because it reads checkpoints.

use crate::checkpoint::CheckpointStore;
use crate::MemoryStore;
pub use rightkit_context_store::cortex_lifecycle::*;
use rightkit_db::rusqlite::OptionalExtension;
use serde_json::json;
use serde_json::Value;
use std::io::Read;

type Result<T> = std::result::Result<T, LifecycleError>;

pub fn promote_checkpoint(
    store: &MemoryStore,
    repository: &str,
    scope: &str,
    id: &str,
) -> Result<Value> {
    let checkpoint = store
        .load_checkpoint(id, crate::time::now_millis() as i64)
        .map_err(storage)?;
    if checkpoint.repository_id != repository || checkpoint.scope_id != scope {
        return Err(fail(
            "checkpoint_scope_denied",
            "checkpoint does not match caller",
        ));
    }
    propose(
        store,
        repository,
        scope,
        &json!({"text":checkpoint.summary,"kind":"episodic",
        "producer":"checkpoint","epistemicClass":"reported",
        "scopeId":scope,"checkpointId":checkpoint.checkpoint_id,"sessionId":checkpoint.session_id,
        "sourceRefs":checkpoint.source_refs,"worktreeRevision":checkpoint.worktree_rev}),
    )
}
