use super::*;

pub async fn fire_schedule_by_id(
    state: &AutomationCtx,
    root: &Path,
    schedule_id: &str,
) -> Result<(), String> {
    if let Some((entry, profile)) = crate::api_schedules::take_transient_bot_run(schedule_id) {
        fire_bot_once(state, root, &entry, profile).await;
        return Ok(());
    }
    let schedules = load_schedules(root)?;
    let entry = schedules
        .get(schedule_id)
        .ok_or_else(|| format!("schedule '{schedule_id}' not found"))?;
    if entry.paused {
        return Err(format!("schedule '{schedule_id}' is paused"));
    }
    fire_schedule(state, root, entry).await;
    Ok(())
}

pub(super) fn scheduled_prompt(
    entry: &ScheduleEntry,
    rendered_recipe_prompt: Option<&str>,
) -> String {
    let mut lines = vec![
        format!("[Scheduled prompt: {}]", entry.id),
        format!("Cron: {}", entry.cron_expr),
        format!("Time zone: {}", entry.time_zone),
        format!("Mode: {}", entry.mode),
    ];
    if let Some(recipe_id) = entry
        .source_recipe_id
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        lines.push(format!("Recipe: {recipe_id}"));
        if !entry.recipe_params.is_empty() {
            lines.push(format!(
                "Recipe params: {}",
                serde_json::to_string(&entry.recipe_params).unwrap_or_else(|_| "{}".to_string())
            ));
        }
    }
    if !entry.skills.is_empty() {
        lines.push(format!("Skills: {}", entry.skills.join(", ")));
    }
    if let Some(toolset) = entry
        .toolset
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        lines.push(format!("Toolset: {toolset}"));
    }
    if let Some(backend) = entry
        .execution_backend
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        lines.push(format!("Execution backend: {backend}"));
    }
    if let Some(workdir) = entry
        .workdir
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        lines.push(format!("Workdir: {workdir}"));
    }
    if !entry.delivery.is_empty() {
        let delivery = entry
            .delivery
            .iter()
            .map(|target| {
                target
                    .target
                    .as_deref()
                    .map(|value| format!("{}:{value}", target.kind))
                    .unwrap_or_else(|| target.kind.clone())
            })
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!("Delivery: {delivery}"));
    }
    lines.push(String::new());
    lines.push(rendered_recipe_prompt.unwrap_or(&entry.prompt).to_string());
    lines.join("\n")
}

pub(super) fn clean_skill_ids(skills: &[String]) -> Vec<String> {
    let mut cleaned = Vec::new();
    for skill in skills {
        let skill = skill.trim();
        if !skill.is_empty() && !cleaned.iter().any(|existing| existing == skill) {
            cleaned.push(skill.to_string());
        }
    }
    cleaned
}

pub(super) fn clean_optional_string(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// One scheduled-job span: the middleware phase and status it records, the span it nests under,
/// the message shown with it, and the extra attributes merged into it.
pub(super) struct ScheduledJobSpan<'a> {
    pub(super) phase: MiddlewarePhase,
    pub(super) status: &'a str,
    pub(super) parent_id: Option<&'a str>,
    pub(super) message: Option<&'a str>,
    pub(super) extra: serde_json::Value,
}

pub(super) fn record_scheduled_job_span(
    state: &AutomationCtx,
    session_id: &str,
    root: &Path,
    entry: &ScheduleEntry,
    span: ScheduledJobSpan<'_>,
) -> Option<String> {
    let ScheduledJobSpan {
        phase,
        status,
        parent_id,
        message,
        extra,
    } = span;
    let definitions = state
        .runtime_middleware
        .lock()
        .unwrap()
        .enabled_for_phase(phase);
    if definitions.is_empty() {
        return None;
    }
    let middleware_ids = definitions
        .iter()
        .map(|definition| definition.id.clone())
        .collect::<Vec<_>>();
    let now = crate::api::now_iso();
    let id = format!(
        "runtime-{}-{}-{}",
        session_id,
        schedule_phase_key(phase),
        current_epoch_millis()
    );
    let attributes = merge_json_objects(
        serde_json::json!({
            "middlewareIds": middleware_ids,
            "middlewareCount": definitions.len(),
            "scheduleId": entry.id,
            "mode": entry.mode,
            "workspaceRoot": root,
            "cronExpr": entry.cron_expr,
            "timeZone": entry.time_zone,
            "toolset": entry.toolset,
            "executionBackend": entry.execution_backend,
            "skillCount": entry.skills.len(),
            "deliveryCount": entry.delivery.len(),
            "sourceRecipeId": entry.source_recipe_id,
            "message": message,
        }),
        extra,
    );
    state
        .runtime_middleware
        .lock()
        .unwrap()
        .record_span(RuntimeSpan {
            id: id.clone(),
            parent_id: parent_id.map(str::to_string),
            session_id: session_id.to_string(),
            turn_id: None,
            phase,
            status: status.to_string(),
            started_at: now.clone(),
            ended_at: Some(now),
            attributes,
        });
    Some(id)
}

pub(super) fn merge_json_objects(
    mut base: serde_json::Value,
    extra: serde_json::Value,
) -> serde_json::Value {
    if let (Some(base), Some(extra)) = (base.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            base.insert(key.clone(), value.clone());
        }
    }
    base
}

pub(super) fn schedule_phase_key(phase: MiddlewarePhase) -> &'static str {
    match phase {
        MiddlewarePhase::ScheduledJobStart => "scheduledJobStart",
        MiddlewarePhase::ScheduledJobEnd => "scheduledJobEnd",
        _ => "scheduledJob",
    }
}

pub(in super::super) fn record_schedule_failure(
    root: &Path,
    entry: &ScheduleEntry,
    session_id: &str,
    message: &str,
) -> ScheduleFireOutcome {
    // S:N3a/S:N4 — even pre-submit failures carry the run's isolation
    // namespace and the captured trigger receipt, so a failure that never
    // reached a session still has honest causal evidence.
    let isolation = TaskIsolationV1::fresh(session_id).ok();
    let chain = [trigger_receipt(
        &entry.id,
        session_id,
        current_epoch_millis(),
    )];
    let structured = causal_message_with_isolation(message, &chain, isolation.as_ref());
    let event = schedule_run_event(
        entry,
        current_epoch_minute(),
        "failed",
        session_id,
        &structured,
    );
    if let Err(record_err) = append_run_event(root, event) {
        warn!(schedule_id = %entry.id, error = %record_err, "failed to record schedule failure");
    }
    ScheduleFireOutcome {
        status: "failed".to_string(),
        message: message.to_string(),
    }
}

pub(in super::super) fn schedule_run_event(
    entry: &ScheduleEntry,
    epoch_minute: i64,
    status: &str,
    session_id: &str,
    message: &str,
) -> ScheduleRunEvent {
    ScheduleRunEvent {
        schema_version: 1,
        schedule_id: entry.id.clone(),
        epoch_minute,
        status: status.to_string(),
        session_id: session_id.to_string(),
        message: message.to_string(),
        started_at: crate::api::now_iso(),
        finished_at: None,
        mode: entry.mode.clone(),
        toolset: entry.toolset.clone(),
        execution_backend: entry.execution_backend.clone(),
        // Requested/default backend is intent, not resolution evidence. The
        // concrete execution path fills this only after session submission or
        // process spawn succeeds.
        resolved_execution_backend: None,
        execution_workspace_id: None,
        execution_workspace_path: None,
        resource_limits: None,
        workdir: entry.workdir.clone(),
        skills: entry.skills.clone(),
        delivery_kinds: entry
            .delivery
            .iter()
            .map(|target| target.kind.clone())
            .collect(),
        source_recipe_id: entry.source_recipe_id.clone(),
        exit_code: None,
        artifact_path: None,
        delivery_status: None,
        delivery_errors: Vec::new(),
    }
}

pub(in super::super) fn mark_local_execution_resolved(event: &mut ScheduleRunEvent) {
    event.resolved_execution_backend = Some("local".to_string());
}

pub(super) fn apply_script_only_execution_audit(
    event: &mut ScheduleRunEvent,
    audit: ScriptOnlyExecutionAudit,
) {
    if audit.resolved_execution_backend.is_some() {
        event.resolved_execution_backend = audit.resolved_execution_backend;
    }
    event.execution_workspace_id = audit.execution_workspace_id;
    event.execution_workspace_path = audit.execution_workspace_path;
    event.resource_limits = audit.resource_limits;
}

pub(in super::super) fn sanitize_id(id: &str) -> String {
    id.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

#[cfg(test)]
mod script_only_timeout_tests {
    use super::*;

    fn entry(max_runtime_seconds: Option<u64>) -> ScheduleEntry {
        serde_json::from_value(serde_json::json!({
            "id": "s",
            "cron_expr": "* * * * *",
            "prompt": "sleep 100000",
            "max_runtime_seconds": max_runtime_seconds,
        }))
        .expect("schedule entry")
    }

    #[test]
    fn unset_or_zero_runtime_gets_the_default_cap() {
        let default = Duration::from_secs(DEFAULT_SCRIPT_ONLY_MAX_RUNTIME_SECONDS);
        assert_eq!(script_only_timeout(&entry(None)), default);
        assert_eq!(script_only_timeout(&entry(Some(0))), default);
        assert_eq!(
            script_only_timeout(&entry(Some(42))),
            Duration::from_secs(42)
        );
    }
}
