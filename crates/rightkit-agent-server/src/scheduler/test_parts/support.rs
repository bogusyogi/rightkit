fn write_schedule(root: &Path, id: &str, cron_expr: &str, prompt: &str) {
    write_schedule_with_time_zone(root, id, cron_expr, prompt, "UTC");
}

fn write_schedule_with_time_zone(
    root: &Path,
    id: &str,
    cron_expr: &str,
    prompt: &str,
    time_zone: &str,
) {
    let path = schedules_path(root);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut schedules = HashMap::new();
    schedules.insert(
        id.to_string(),
        ScheduleEntry {
            id: id.to_string(),
            cron_expr: cron_expr.to_string(),
            prompt: prompt.to_string(),
            time_zone: time_zone.to_string(),
            skills: Vec::new(),
            workdir: None,
            toolset: None,
            execution_backend: None,
            delivery: Vec::new(),
            script_allowlist: Vec::new(),
            mode: default_job_mode(),
            paused: false,
            source_recipe_id: None,
            recipe_params: BTreeMap::new(),
            max_runtime_seconds: None,
        },
    );
    std::fs::write(path, serde_json::to_string_pretty(&schedules).unwrap()).unwrap();
}

fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "sched-{name}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn epoch_minute_from_civil(year: i32, month: u32, day: u32, hour: u8, minute: u8) -> i64 {
    rightkit_time::days_from_civil(i64::from(year), month, day) * 1440
        + hour as i64 * 60
        + minute as i64
}

fn base_entry(id: &str) -> ScheduleEntry {
    ScheduleEntry {
        id: id.to_string(),
        cron_expr: "* * * * *".to_string(),
        prompt: "do something".to_string(),
        time_zone: "UTC".to_string(),
        skills: Vec::new(),
        workdir: None,
        toolset: None,
        execution_backend: None,
        delivery: Vec::new(),
        script_allowlist: Vec::new(),
        mode: "agent".to_string(),
        paused: false,
        source_recipe_id: None,
        recipe_params: BTreeMap::new(),
        max_runtime_seconds: None,
    }
}

/// A daemon that enforces licensing and holds the schedules feature.
fn schedules_state() -> DaemonState {
    crate::scratch_state::use_scratch_state();
    let mut state = DaemonState::new("");
    state.license_enforced = true;
    state
        .licensed_features
        .lock()
        .unwrap()
        .insert("schedules".to_string());
    state
}

/// Records `root` as trusted in a throwaway trust store until dropped. Holds the process
/// environment lock, because the store is named by an environment variable.
struct TrustedRoot {
    name: String,
    previous: Option<std::ffi::OsString>,
    _store: tempfile::TempDir,
    _env: std::sync::MutexGuard<'static, ()>,
}

impl Drop for TrustedRoot {
    fn drop(&mut self) {
        match self.previous.take() {
            Some(value) => std::env::set_var(&self.name, value),
            None => std::env::remove_var(&self.name),
        }
    }
}

fn trust(root: &Path) -> TrustedRoot {
    let env = crate::test_support::process_env_lock();
    let store = tempfile::tempdir().unwrap();
    let key = rightkit_agent_config::workspace_trust_key(&root.to_string_lossy());
    let file = store.path().join("workspace-trust.json");
    std::fs::write(
        &file,
        json!({"projects": {key: {"trust": "trusted", "approvedBy": "user", "updatedAt": "t"}}})
            .to_string(),
    )
    .unwrap();
    let name = rightkit_agent_config::env_name("WORKSPACE_TRUST_STORE");
    let previous = std::env::var_os(&name);
    std::env::set_var(&name, &file);
    TrustedRoot {
        name,
        previous,
        _store: store,
        _env: env,
    }
}
