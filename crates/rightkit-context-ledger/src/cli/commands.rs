use super::*;

/// Product state root (C1): `Orthic Labs/Membrane/state` under the per-user data directory.
/// `RIGHTKIT_CONTEXT_STATE_ROOT` overrides it for tests and isolated runs.
pub fn state_root() -> PathBuf {
    crate::paths::state_root()
}

/// The one Cortex store path: the debug-only `CORTEX_DB` override (compiled out of release
/// builds), else the store under the state root (A6: the layout does not move). Push, the hook
/// and pull existence checks, the in-process readers and the resident all resolve it here.
pub fn cortex_db_path() -> PathBuf {
    crate::qa_env::cortex_db()
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| state_root().join("tools/.cache/memory/cortex-engine.db"))
}
