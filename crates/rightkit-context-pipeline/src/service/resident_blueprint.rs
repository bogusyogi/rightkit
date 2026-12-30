use super::*;

pub fn supervisor_stage(stage: &Arc<Mutex<String>>) -> String {
    stage
        .lock()
        .map(|current| current.clone())
        .unwrap_or_else(|_| "unknown".to_owned())
}

pub fn drain_resident_repositories(state: &Arc<Mutex<ResidentBlueprintState>>) {
    if let Ok(mut state) = state.lock() {
        for repo in state.repos.drain(..) {
            if let Err(error) = repo.service.drain() {
                stderr_line!("resident Blueprint drain failed: {error:?}");
            }
        }
    }
}

pub fn wait_for_thread_exit(thread: &std::thread::JoinHandle<()>, timeout: Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    while !thread.is_finished() {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        rightkit_wait::named("resident thread exit").settle(Duration::from_millis(5));
    }
    true
}

pub fn resident_blueprint_service(repo_root: &Path) -> Option<Arc<NativeService>> {
    let slot = RESIDENT_BLUEPRINT.get()?;
    let current = slot.lock().ok()?;
    let resident = current.as_ref()?;
    let state = resident.state.lock().ok()?;
    let wanted = std::fs::canonicalize(repo_root)
        .map(|path| path.to_string_lossy().to_lowercase())
        .unwrap_or_else(|_| repo_root.to_string_lossy().to_lowercase());
    state
        .repos
        .iter()
        .find(|repo| {
            if repo
                .root
                .eq_ignore_ascii_case(repo_root.to_string_lossy().as_ref())
            {
                return true;
            }
            std::fs::canonicalize(&repo.root)
                .map(|path| path.to_string_lossy().to_lowercase() == wanted)
                .unwrap_or(false)
        })
        .filter(|repo| repo.watched())
        .map(|repo| Arc::clone(&repo.service))
}

pub fn lifecycle_control() -> LifecycleControl {
    LIFECYCLE_CONTROL
        .get_or_init(|| RwLock::new(LifecycleControl::default()))
        .read()
        .map(|control| control.clone())
        .unwrap_or_default()
}

pub fn open_installed_store() -> Result<crate::MemoryStore, String> {
    if let Some(store) = resident_store() {
        return Ok(store);
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let runtime = runtime_from_installed_exe(&exe)?;
    if let Some(parent) = runtime.db.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    crate::MemoryStore::try_open(
        crate::MemDb::open(&runtime.db).map_err(|error| error.to_string())?,
    )
}

pub fn emit_lifecycle(event: &str, reason: Option<&str>) {
    let mut value = serde_json::json!({
        "event": event,
        "pid": std::process::id(),
        "observedAtUnixMs": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or_default(),
    });
    if let Some(reason) = reason {
        value["reason"] = serde_json::Value::String(reason.to_owned());
    }
    crate::lifecycle_log::emit(value);
}

/// Foreground hook owner. Opens persisted Cortex rows without loading the
/// optional embedding runtime; callers use its lexical read-only arm.
pub fn open_installed_lexical_store() -> Result<crate::MemoryStore, String> {
    if let Some(store) = resident_store() {
        return Ok(store);
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let runtime = runtime_from_installed_exe(&exe)?;
    // Hook startup is a read-only bounded path.  In particular, do not create
    // an absent store here: missing sealed state must become a typed omission.
    crate::MemoryStore::try_open_lexical(
        crate::MemDb::open_read_only(&runtime.db).map_err(|error| error.to_string())?,
    )
}
