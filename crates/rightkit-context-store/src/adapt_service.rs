//! Resident Adapt application service. MCP is inspection-only; local operator
//! commands keep the existing reviewed Cortex admission boundary. No DB path
//! can be selected by a transport and no call starts a daemon.
use crate::{store::TasteDeliveryInventoryV1, MemoryStore};
use rightkit_adapt::{delivery::*, insights::IssueState, learner, scope::ScopeDimensions};
use rightkit_db::rusqlite::{self, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Locate the workspace/state root the daemon wrote sidecars under, from the
/// event DB path. A store outside the conventional `<workspace>/tools/...`
/// layout, or in memory, has no root — the learner lane then reports typed
/// unobserved rather than guessing.
pub fn learner_workspace_root(store: &MemoryStore) -> Option<PathBuf> {
    store.db().event_db_path().and_then(|path| {
        path.ancestors()
            .find(|ancestor| ancestor.file_name().is_some_and(|name| name == "tools"))
            .and_then(Path::parent)
            .map(Path::to_path_buf)
    })
}

pub fn learner_proposals_path(store: &MemoryStore) -> Option<PathBuf> {
    let root = learner_workspace_root(store)?;
    Some(root.join(crate::background_review::DEFAULT_PROPOSALS_RELATIVE_PATH))
}
