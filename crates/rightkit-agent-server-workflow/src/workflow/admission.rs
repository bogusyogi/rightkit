//! The HTTP, cron and monitor paths use one occurrence policy and journal payload.
use rightkit_agent_engine_api_workflows::error::WorkflowApiError;
use rightkit_agent_engine_storage::{
    WorkflowCommandRow, WorkflowOccurrenceRow, WorkflowQueueRow, WorkflowRunRow,
    WorkflowTriggerEventRow,
};
use rightkit_workflow::control_plane::{
    domain::{workflow_id, workflow_version_id, LifecyclePhase, LifecycleState, Revision},
    prelude::{DedupeStrategy, MisfirePolicy, OccurrencePolicy, OverlapPolicy},
    reducer::Command,
};
use serde_json::Value;

pub fn occurrence_policy(
    trigger: &rightkit_agent_engine_storage::WorkflowTriggerRow,
) -> Result<OccurrencePolicy, WorkflowApiError> {
    let overlap_policy = match trigger.overlap_policy.as_str() {
        "allow" => OverlapPolicy::Allow,
        "queue" => OverlapPolicy::Queue,
        "forbid" => OverlapPolicy::Forbid,
        _ => return Err(WorkflowApiError::conflict("invalid stored overlap policy")),
    };
    let misfire_policy = match trigger.misfire_policy.as_str() {
        "skip" => MisfirePolicy::Skip,
        "coalesce" => MisfirePolicy::Coalesce,
        "bounded_catchup" => MisfirePolicy::BoundedCatchUp,
        _ => return Err(WorkflowApiError::conflict("invalid stored misfire policy")),
    };
    Ok(OccurrencePolicy {
        version_pin: trigger.version_pin.clone(),
        dedupe_strategy: DedupeStrategy::IdempotencyKey,
        misfire_policy,
        overlap_policy,
        max_concurrency: trigger.concurrency_cap.max(1) as u32,
    })
}

pub struct TriggerRunParts {
    pub snapshot: LifecycleState,
    pub command: Command,
    pub run: WorkflowRunRow,
    pub command_row: WorkflowCommandRow,
    pub journal_payload: String,
    pub journal_created_at: String,
    pub root_queue: WorkflowQueueRow,
}

pub fn trigger_run_admission(
    trigger: &rightkit_agent_engine_storage::WorkflowTriggerRow,
    version: &rightkit_agent_engine_storage::WorkflowVersionRow,
    occurrence: &WorkflowOccurrenceRow,
    event: &WorkflowTriggerEventRow,
    now_ms: i64,
) -> TriggerRunParts {
    let run_id = format!("wfr_{}", unique_suffix());
    let now = crate::workflow::triggers::format_unix_ms_as_iso(now_ms);
    let input = event.data_json.clone();
    let root_node = serde_json::from_str::<Value>(&version.compiled_plan_json)
        .ok()
        .and_then(|value| {
            value
                .get("entry_node")
                .or_else(|| value.get("entryNode"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "root".into());
    let snapshot = LifecycleState {
        workflow_id: workflow_id(trigger.workflow_id.clone()),
        version_id: workflow_version_id(version.id.clone()),
        revision: Revision(0),
        phase: LifecyclePhase::Pending,
    };
    let command_id = format!("wfc_{}", unique_suffix());
    let command = Command {
        command_id: command_id.clone(),
        kind: "start".into(),
        run_id: rightkit_workflow::control_plane::domain::run_id(&run_id),
        expected_revision: Revision(0),
        payload_json: input.clone(),
    };
    let run = WorkflowRunRow {
        id: run_id.clone(),
        workflow_id: trigger.workflow_id.clone(),
        workflow_version_id: version.id.clone(),
        parent_run_id: None,
        lifecycle_phase: "pending".into(),
        lifecycle_revision: 0,
        initiated_by_kind: "trigger".into(),
        initiated_by_ref: Some(occurrence.id.clone()),
        trigger_payload_json: Some(input.clone()),
        input_json: input.clone(),
        started_at: now.clone(),
        terminal_at: None,
        terminal_failure_class: None,
        runs_root_durable: true,
    };
    let command_row = WorkflowCommandRow {
        run_id: run_id.clone(),
        command_id,
        expected_revision: 0,
        command_kind: "start".into(),
        payload_json: input.clone(),
        created_at: now.clone(),
    };
    let root_queue = WorkflowQueueRow {
        run_id,
        node_id: root_node,
        available_at: now,
        priority: 0,
        claimed_by: None,
        claim_fence: None,
    };
    TriggerRunParts {
        snapshot,
        command,
        run,
        command_row,
        journal_payload: event.data_json.clone(),
        journal_created_at: crate::workflow::triggers::format_unix_ms_as_iso(now_ms),
        root_queue,
    }
}

pub fn unique_suffix() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos().to_string())
        .unwrap_or_else(|_| "0".into())
}
