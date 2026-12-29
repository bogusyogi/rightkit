use super::*;

pub(super) fn validated_schedule_id(value: &str) -> Result<String, StatusCode> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(trimmed.to_string())
}

pub(super) fn normalize_schedule_time_zone(value: &str) -> Result<String, StatusCode> {
    crate::scheduler::normalize_time_zone(value).map_err(|_| StatusCode::BAD_REQUEST)
}

pub(super) fn validated_cron_expr(value: &str, time_zone: &str) -> Result<String, StatusCode> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    crate::scheduler::next_due_epoch_minute_in_time_zone(
        trimmed,
        time_zone,
        crate::scheduler::current_epoch_minute(),
        366 * 24 * 60,
    )
    .map_err(|_| StatusCode::BAD_REQUEST)?;
    Ok(trimmed.to_string())
}

pub(super) fn validated_prompt(value: &str) -> Result<String, StatusCode> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        Err(StatusCode::BAD_REQUEST)
    } else {
        Ok(trimmed.to_string())
    }
}

pub(super) fn clean_string_list(values: Vec<String>) -> Vec<String> {
    values
        .into_iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect()
}

pub(super) fn clean_optional_string(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

pub(super) fn validated_optional_workdir(
    value: Option<&str>,
    workspace_root: &FsPath,
) -> Result<Option<String>, StatusCode> {
    let Some(value) = clean_optional_string(value) else {
        return Ok(None);
    };
    let path = PathBuf::from(&value);
    if !path.is_absolute() {
        return Err(StatusCode::BAD_REQUEST);
    }
    if !path_stays_inside(&path, workspace_root) {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(Some(value))
}

pub(super) fn path_stays_inside(path: &FsPath, root: &FsPath) -> bool {
    normalize_lexical(path).starts_with(normalize_lexical(root))
}

pub(super) fn normalize_lexical(path: &FsPath) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub(super) fn validated_delivery(
    delivery: Vec<DeliveryTarget>,
) -> Result<Vec<DeliveryTarget>, StatusCode> {
    if delivery.iter().any(|target| target.kind.trim().is_empty()) {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(delivery
        .into_iter()
        .map(|mut target| {
            target.kind = target.kind.trim().to_string();
            target.target = clean_optional_string(target.target.as_deref());
            target
        })
        .collect())
}

pub(super) fn validated_mode(value: &str) -> Result<String, StatusCode> {
    if value.eq_ignore_ascii_case("agent") {
        Ok("agent".to_string())
    } else if value.eq_ignore_ascii_case("scriptOnly") {
        Ok("scriptOnly".to_string())
    } else {
        Err(StatusCode::BAD_REQUEST)
    }
}

pub(super) async fn delete_schedule_handler(
    State(state): State<DaemonState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<ScheduleWorkspaceQuery>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    enforce_trusted_source_authority(&headers)?;
    require_license_feature(&state, "schedules")?;
    let root = schedule_workspace_root(&q);
    let store = schedule_store(&root);
    if !store.exists() {
        return Err(StatusCode::NOT_FOUND);
    }
    let (removed, unpaused) = store
        .update(|records| {
            let removed = records.remove(&id).ok_or(StatusCode::NOT_FOUND)?;
            Ok::<_, StatusCode>((removed, unpaused_count(records)))
        })
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;
    crate::api_clients::supervisor_seed_startup_residency(unpaused);
    crate::scheduler::disable_workflow_schedule_compat(&state, &root, &id);
    record_schedule_admin_audit(
        &root,
        &id,
        "delete",
        "persisted",
        // A record that cannot be read can still be deleted.
        entry_of(&removed).map_or(Value::Null, |entry| {
            schedule_admin_audit_details(&entry, None)
        }),
    )
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(serde_json::json!({
        "deleted": true,
        "id": id,
        "scheduleStorePath": schedules_store_path(&root),
    })))
}

pub(super) fn schedule_workspace_root(q: &ScheduleWorkspaceQuery) -> PathBuf {
    if q.workspace_root.trim().is_empty() {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    } else {
        PathBuf::from(q.workspace_root.trim())
    }
}

pub fn schedules_store_path(root: &FsPath) -> PathBuf {
    root.join(rightkit_agent_config::state_dir_name())
        .join("schedules.json")
}

pub(super) fn schedule_runs_store_path(root: &FsPath) -> PathBuf {
    root.join(rightkit_agent_config::state_dir_name())
        .join("schedule-runs.json")
}

pub(super) fn schedule_admin_audit_store_path(root: &FsPath) -> PathBuf {
    root.join(rightkit_agent_config::state_dir_name())
        .join("schedule-admin-audit.json")
}

pub(super) fn unpaused_count(records: &Map<String, Value>) -> usize {
    records
        .values()
        .filter(|record| record.get("paused").and_then(Value::as_bool) != Some(true))
        .count()
}

pub(crate) fn schedule_store(root: &FsPath) -> ScheduleStore {
    ScheduleStore::new(schedules_store_path(root))
}

pub fn load_api_schedules(root: &FsPath) -> Result<HashMap<String, ScheduleEntry>, String> {
    Ok(schedule_store(root).entries()?)
}

/// Change the record of schedule `id` as stored; a schedule that is not there is `NOT_FOUND`.
/// Returns the record as it is now.
pub(super) fn change_schedule(
    root: &FsPath,
    id: &str,
    change: impl FnOnce(&mut Value) -> Result<(), StatusCode>,
) -> Result<ScheduleEntry, StatusCode> {
    let store = schedule_store(root);
    if !store.exists() {
        return Err(StatusCode::NOT_FOUND);
    }
    store
        .update(|records| {
            let record = records.get_mut(id).ok_or(StatusCode::NOT_FOUND)?;
            change(record)?;
            entry_of(record).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
        })
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
}

pub fn load_api_schedule_runs(root: &FsPath) -> Result<StoredScheduleRunState, String> {
    let path = schedule_runs_store_path(root);
    if !path.exists() {
        return Ok(StoredScheduleRunState::default());
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("failed to read schedule runs '{}': {e}", path.display()))?;
    serde_json::from_str(&text)
        .map_err(|e| format!("invalid schedule runs '{}': {e}", path.display()))
}

pub fn save_api_schedule_runs(root: &FsPath, state: &StoredScheduleRunState) -> Result<(), String> {
    let path = schedule_runs_store_path(root);
    let text = serde_json::to_string_pretty(state)
        .map_err(|e| format!("failed to serialize schedule runs: {e}"))?;
    rightkit_fs::atomic_write_with(
        &path,
        rightkit_fs::AtomicOptions {
            create_parents: true,
            ..rightkit_fs::AtomicOptions::default()
        },
        |f| std::io::Write::write_all(f, text.as_bytes()),
    )
    .map_err(|e| format!("failed to write '{}': {e}", path.display()))
}

pub fn load_schedule_admin_audit(root: &FsPath) -> Result<StoredScheduleAdminAuditState, String> {
    let path = schedule_admin_audit_store_path(root);
    if !path.exists() {
        return Ok(StoredScheduleAdminAuditState::default());
    }
    let text = std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "failed to read schedule admin audit '{}': {e}",
            path.display()
        )
    })?;
    serde_json::from_str(&text)
        .map_err(|e| format!("invalid schedule admin audit '{}': {e}", path.display()))
}

pub fn save_schedule_admin_audit(
    root: &FsPath,
    state: &StoredScheduleAdminAuditState,
) -> Result<(), String> {
    let path = schedule_admin_audit_store_path(root);
    let text = serde_json::to_string_pretty(state)
        .map_err(|e| format!("failed to serialize schedule admin audit: {e}"))?;
    rightkit_fs::atomic_write_with(
        &path,
        rightkit_fs::AtomicOptions {
            create_parents: true,
            ..rightkit_fs::AtomicOptions::default()
        },
        |f| std::io::Write::write_all(f, text.as_bytes()),
    )
    .map_err(|e| format!("failed to write '{}': {e}", path.display()))
}

#[cfg(test)]
mod schedule_store_tests {
    use super::*;

    fn bot(id: &str) -> Value {
        json!({
            "id": id, "cron_expr": "0 9 * * *", "prompt": "p", "time_zone": "UTC", "paused": true,
            "botProfile": {"id": "b", "enabled": true},
            "trigger": {"kind": "cron", "expression": "0 9 * * *", "time_zone": "UTC"},
            "lifecycle": {"paused": true, "overlap": "skip", "misfire": "skip", "retryLimit": 2},
            "fromTomorrow": {"a": [1, 2]}
        })
    }

    #[test]
    fn resuming_one_schedule_touches_nothing_else() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = schedules_store_path(dir.path());
        std::fs::create_dir_all(path.parent().expect("state dir")).expect("state dir");
        std::fs::write(
            &path,
            json!({"one": bot("one"), "two": bot("two")}).to_string(),
        )
        .expect("schedules");

        let entry = change_schedule(dir.path(), "one", |record| {
            set_paused(record, false);
            Ok(())
        })
        .expect("resumed");
        assert!(!entry.paused);

        let mut resumed = bot("one");
        resumed["paused"] = false.into();
        resumed["lifecycle"]["paused"] = false.into();
        let records = schedule_store(dir.path()).records().expect("records");
        assert_eq!(records["one"], resumed);
        assert_eq!(records["two"], bot("two"));
        assert_eq!(
            change_schedule(dir.path(), "three", |_| Ok(())).err(),
            Some(StatusCode::NOT_FOUND)
        );
    }
}
