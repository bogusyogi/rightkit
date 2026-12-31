use super::*;

pub(super) async fn admit_occurrence(
    State(state): State<AutomationCtx>,
    Path(id): Path<String>,
) -> Result<(axum::http::StatusCode, Json<Value>), WorkflowApiError> {
    let wf = workflow_state(&state)?;
    ensure_enabled(wf)?;
    let storage = wf.storage.lock().await;
    let repo = WorkflowRepository::new(storage.conn());
    let trigger = repo
        .find_trigger(&id)
        .map_err(WorkflowApiError::from)?
        .ok_or_else(|| WorkflowApiError::not_found(format!("trigger `{id}`")))?;
    if !trigger.enabled {
        return Err(WorkflowApiError::conflict("trigger is disabled"));
    }
    let version = if let Some(version_id) = trigger.version_pin.as_deref() {
        repo.find_version(version_id)
            .map_err(WorkflowApiError::from)?
    } else {
        repo.list_versions(&trigger.workflow_id)
            .map_err(WorkflowApiError::from)?
            .into_iter()
            .find(|version| version.publication_state == "published")
    }
    .filter(|version| {
        version.workflow_id == trigger.workflow_id && version.publication_state == "published"
    })
    .ok_or_else(|| WorkflowApiError::conflict("trigger has no published workflow version"))?;
    let clock = SystemClock::new();
    let now_ms = clock.now_unix_ms();
    let now = crate::workflow::triggers::format_unix_ms_as_iso(now_ms);
    let delivery_id = format!("manual-{}", unique_suffix());
    let source = format!("{app}:manual", app = crate::host_identity::app());
    let content_hash =
        rightkit_workflow::control_plane::domain::ContentHash::sha256(b"{\"manual\":true}");
    let event_id = crate::workflow::triggers::derive_event_id(&source, &delivery_id, now_ms);
    let dedupe_key = crate::workflow::triggers::derive_dedupe_key(
        &source,
        &delivery_id,
        &content_hash,
        Some(&trigger.id),
    );
    let event = WorkflowTriggerEventRow {
        id: event_id.to_string(),
        trigger_id: Some(trigger.id.clone()),
        source: source.clone(),
        event_type: "manual".into(),
        external_id: Some(delivery_id.clone()),
        dedupe_key: dedupe_key.clone(),
        content_hash: content_hash.to_string(),
        trust_json: json!({"level":"trusted","authenticated":true,"principal":"local-user","admissionPolicy":"manual-control-plane"}).to_string(),
        data_json: "{\"manual\":true}".into(),
        raw_artifact_id: None,
        occurred_at: now.clone(),
        received_at: now.clone(),
    };
    let normalized = crate::workflow::triggers::NormalizedTriggerEvent {
        spec_version: crate::workflow::triggers::NormalizedTriggerEvent::spec_version().into(),
        id: event_id,
        trigger_id: Some(rightkit_workflow::control_plane::domain::trigger_id(
            trigger.id.clone(),
        )),
        external_id: Some(delivery_id),
        source,
        type_: "manual".into(),
        subject: None,
        time: now.clone(),
        received_at: now,
        data_content_type: "application/json".into(),
        data_schema: None,
        data: crate::workflow::triggers::NormalizedData::from_json(json!({"manual":true}))
            .map_err(|error| WorkflowApiError::bad_request(error.to_string()))?,
        trust: crate::workflow::triggers::TrustInfo {
            level: crate::workflow::triggers::TrustLevel::Trusted,
            authenticated: true,
            origin: crate::workflow::triggers::TrustOrigin::SessionOrigin,
            principal: "local-user".into(),
            admission_policy: "manual-control-plane".into(),
            signature_algorithm: None,
            signature_key_id: None,
            actor_association: None,
            workspace_trust: None,
            findings: Vec::new(),
        },
        dedupe_key,
        content_hash,
        raw_artifact: None,
        correlation_id: None,
        causation_id: None,
        trace_parent: None,
        extensions: Default::default(),
    };
    let policy = occurrence_policy(&trigger)?;
    let decision = crate::workflow::triggers::OccurrenceAdmissionLayer::new(storage.conn())
        .evaluate(
            &crate::workflow::triggers::OccurrenceInputs {
                normalized_event: &normalized,
                event_row: &event,
                trigger_row: &trigger,
                policy: &policy,
            },
            &clock,
        )
        .map_err(|error| WorkflowApiError::bad_request(error.to_string()))?;
    let mut occurrence = decision.row().clone();
    if occurrence.selected_version_id.is_none() {
        occurrence.selected_version_id = Some(version.id.clone());
    }
    let run_parts = matches!(
        decision,
        crate::workflow::triggers::OccurrenceDecision::Admit(_)
            | crate::workflow::triggers::OccurrenceDecision::Coalesce(_)
    )
    .then(|| trigger_run_admission(&trigger, &version, &occurrence, &event, now_ms));
    let writer = WorkflowTriggerWriter::new(storage.conn());
    let outcome = if let Some(parts) = run_parts.as_ref() {
        let journal = JournalAppend {
            run_id: &parts.run.id,
            event_kind: "run_started",
            node_id: None,
            payload_json: &parts.journal_payload,
            created_at: &parts.journal_created_at,
        };
        let projection = ProjectionUpdate {
            run_id: &parts.run.id,
            run_phase: Some("running"),
            ..Default::default()
        };
        writer.admit_internal_event(
            &event,
            &occurrence,
            Some(&TriggerRunAdmission {
                snapshot: &parts.snapshot,
                reducer_command: &parts.command,
                run: &parts.run,
                command: &parts.command_row,
                outcome_json: "{}",
                event: &journal,
                projection: &projection,
                root_queue: &parts.root_queue,
            }),
        )
    } else {
        writer.admit_internal_event(&event, &occurrence, None)
    }
    .map_err(WorkflowApiError::from)?;
    if !outcome.duplicate {
        let _ = crate::workflow::continuations::match_event_waits(
            storage.conn(),
            &normalized.type_,
            normalized.correlation_id.as_deref().unwrap_or(""),
            &normalized.data.as_value(),
            now_ms,
        );
    }
    Ok((
        axum::http::StatusCode::CREATED,
        Json(json!({"occurrence":occurrence,"runId":outcome.run_id,"duplicate":outcome.duplicate})),
    ))
}

pub(crate) async fn admit_manual_occurrence(
    state: AutomationCtx,
    trigger_id: String,
) -> Result<Value, WorkflowApiError> {
    let (_, Json(value)) = admit_occurrence(State(state), Path(trigger_id)).await?;
    Ok(value)
}

pub(super) async fn get_occurrence(
    State(state): State<AutomationCtx>,
    Path(id): Path<String>,
) -> Result<Json<Value>, WorkflowApiError> {
    let wf = workflow_state(&state)?;
    ensure_enabled(wf)?;
    let storage = wf.storage.lock().await;
    let repo = WorkflowRepository::new(storage.conn());
    Ok(Json(json!(repo
        .find_occurrence(&id)
        .map_err(WorkflowApiError::from)?
        .ok_or_else(|| WorkflowApiError::not_found(format!(
            "occurrence `{id}`"
        )))?)))
}

pub(super) async fn get_approval(
    State(state): State<AutomationCtx>,
    Path(id): Path<String>,
) -> Result<Json<Value>, WorkflowApiError> {
    let wf = workflow_state(&state)?;
    ensure_enabled(wf)?;
    let storage = wf.storage.lock().await;
    let repo = WorkflowRepository::new(storage.conn());
    Ok(Json(json!(repo
        .find_approval(&id)
        .map_err(WorkflowApiError::from)?
        .ok_or_else(|| WorkflowApiError::not_found(format!(
            "approval `{id}`"
        )))?)))
}

pub(super) async fn get_effect(
    State(state): State<AutomationCtx>,
    Path(id): Path<String>,
) -> Result<Json<Value>, WorkflowApiError> {
    let wf = workflow_state(&state)?;
    ensure_enabled(wf)?;
    let storage = wf.storage.lock().await;
    let repo = WorkflowRepository::new(storage.conn());
    Ok(Json(json!(repo
        .find_effect(&id)
        .map_err(WorkflowApiError::from)?
        .ok_or_else(|| WorkflowApiError::not_found(format!(
            "effect `{id}`"
        )))?)))
}

pub(super) async fn get_attempt(
    State(state): State<AutomationCtx>,
    Path(id): Path<String>,
) -> Result<Json<Value>, WorkflowApiError> {
    let wf = workflow_state(&state)?;
    ensure_enabled(wf)?;
    let storage = wf.storage.lock().await;
    let repo = WorkflowRepository::new(storage.conn());
    Ok(Json(json!(repo
        .find_attempt(&id)
        .map_err(WorkflowApiError::from)?
        .ok_or_else(|| WorkflowApiError::not_found(format!(
            "attempt `{id}`"
        )))?)))
}

pub(super) async fn list_attempts(
    State(state): State<AutomationCtx>,
    Path(id): Path<String>,
) -> Result<Json<Value>, WorkflowApiError> {
    let wf = workflow_state(&state)?;
    ensure_enabled(wf)?;
    let storage = wf.storage.lock().await;
    let repo = WorkflowRepository::new(storage.conn());
    if repo
        .find_run(&id)
        .map_err(WorkflowApiError::from)?
        .is_none()
    {
        return Err(WorkflowApiError::not_found(format!("run `{id}`")));
    }
    Ok(Json(
        json!({"items": repo.list_attempts(&id).map_err(WorkflowApiError::from)?}),
    ))
}

pub(super) async fn list_evidence(
    State(state): State<AutomationCtx>,
    Path(id): Path<String>,
) -> Result<Json<Value>, WorkflowApiError> {
    let wf = workflow_state(&state)?;
    ensure_enabled(wf)?;
    let storage = wf.storage.lock().await;
    let repo = WorkflowRepository::new(storage.conn());
    if repo
        .find_run(&id)
        .map_err(WorkflowApiError::from)?
        .is_none()
    {
        return Err(WorkflowApiError::not_found(format!("run `{id}`")));
    }
    Ok(Json(
        json!({"items": repo.list_evidence(&id).map_err(WorkflowApiError::from)?}),
    ))
}

pub(super) async fn list_effects(
    State(state): State<AutomationCtx>,
    Path(id): Path<String>,
) -> Result<Json<Value>, WorkflowApiError> {
    let wf = workflow_state(&state)?;
    ensure_enabled(wf)?;
    let storage = wf.storage.lock().await;
    let repo = WorkflowRepository::new(storage.conn());
    if repo
        .find_run(&id)
        .map_err(WorkflowApiError::from)?
        .is_none()
    {
        return Err(WorkflowApiError::not_found(format!("run `{id}`")));
    }
    Ok(Json(
        json!({"items": repo.list_effects(&id).map_err(WorkflowApiError::from)?}),
    ))
}

pub(super) async fn list_inbox(
    State(state): State<AutomationCtx>,
) -> Result<Json<Value>, WorkflowApiError> {
    let wf = workflow_state(&state)?;
    ensure_enabled(wf)?;
    let storage = wf.storage.lock().await;
    let repo = WorkflowRepository::new(storage.conn());
    let items = repo.list_open_attention(200).map_err(WorkflowApiError::from)?
        .into_iter().map(|item| json!({
            "id": item.id, "kind": item.kind, "state": item.state,
            "severity": item.severity, "title": item.title, "summary": item.summary,
            "runId": item.run_id, "nodeId": item.node_id, "effectId": item.effect_id,
            "approvalId": item.approval_id, "deepLink": serde_json::from_str::<Value>(&item.deep_link_json).unwrap_or(Value::Null),
            "createdAt": item.created_at, "updatedAt": item.updated_at,
        })).collect::<Vec<_>>();
    Ok(Json(json!({"items": items, "nextCursor": Value::Null})))
}

pub(super) async fn decide_inbox_item(
    State(state): State<AutomationCtx>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Result<Json<Value>, WorkflowApiError> {
    let wf = workflow_state(&state)?;
    ensure_enabled(wf)?;
    let decision = payload.get("decision").and_then(Value::as_str);
    if !matches!(decision, Some("approved" | "denied")) {
        return Err(WorkflowApiError::bad_request(
            "decision must be approved or denied",
        ));
    }
    let authorization = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .filter(|value| value.starts_with("Bearer "))
        .ok_or_else(|| WorkflowApiError::bad_request("authenticated actor is required"))?;
    let actor_hash =
        rightkit_workflow::control_plane::domain::ContentHash::sha256(authorization.as_bytes());
    let actor = format!("local:{}", &actor_hash.as_str()[7..19]);
    let storage = wf.storage.lock().await;
    let repo = WorkflowRepository::new(storage.conn());
    let attention = repo
        .list_open_attention(200)
        .map_err(WorkflowApiError::from)?
        .into_iter()
        .find(|item| item.id == id)
        .ok_or_else(|| WorkflowApiError::not_found(format!("inbox item `{id}`")))?;
    let approval_id = attention.approval_id.ok_or_else(|| {
        WorkflowApiError::bad_request("inbox item does not require an approval decision")
    })?;
    let decision_state = if decision == Some("approved") {
        "approved"
    } else {
        "rejected"
    };
    let approval = repo
        .find_approval(&approval_id)
        .map_err(WorkflowApiError::from)?
        .ok_or_else(|| WorkflowApiError::not_found(format!("approval `{approval_id}`")))?;
    let node = repo
        .find_node_state(&approval.run_id, &approval.node_id)
        .map_err(WorkflowApiError::from)?
        .ok_or_else(|| WorkflowApiError::conflict("approval node state is missing"))?;
    let generation = repo
        .list_attempts(&approval.run_id)
        .map_err(WorkflowApiError::from)?
        .into_iter()
        .filter(|attempt| attempt.node_id == approval.node_id)
        .max_by_key(|attempt| attempt.attempt)
        .map(|attempt| attempt.lease_fence)
        .unwrap_or(node.attempt);
    let phase = match node.phase.as_str() {
        "ready" => NodePhase::Ready,
        "claimed" => NodePhase::Claimed,
        "running" => NodePhase::Running,
        "waiting" => NodePhase::Waiting,
        "succeeded" => NodePhase::Succeeded,
        "skipped" => NodePhase::Skipped,
        "failed" => NodePhase::Failed,
        _ => NodePhase::Cancelled,
    };
    let now = now_string();
    let now_ms = chrono_like_now_ms();
    let command_id = format!("wdc_{}", unique_suffix());
    let command = rightkit_agent_engine_storage::WorkflowCommandRow {
        run_id: approval.run_id.clone(),
        command_id: command_id.clone(),
        expected_revision: node.last_reducer_revision,
        command_kind: "approval_decide".into(),
        payload_json: serde_json::json!({"approvalId": approval_id, "decision": decision_state})
            .to_string(),
        created_at: now.clone(),
    };
    let node_command = NodeCommand {
        command_id: command_id.clone(),
        kind: CommandKind::ApprovalDecide,
        node_id: approval.node_id.clone(),
        expected_revision: Revision(node.last_reducer_revision as u64),
        generation: generation as u64,
        approval_decision: Some(if decision_state == "approved" {
            ApprovalDecisionKind::Approved
        } else {
            ApprovalDecisionKind::Rejected
        }),
        effect_observation: None,
    };
    let snapshot = NodeLifecycleState {
        node_id: approval.node_id.clone(),
        revision: Revision(node.last_reducer_revision as u64),
        generation: generation as u64,
        phase,
    };
    let event = rightkit_agent_engine_storage::JournalAppend {
        run_id: &approval.run_id,
        event_kind: "approval_decided",
        node_id: Some(&approval.node_id),
        payload_json: &command.payload_json,
        created_at: &now,
    };
    let projection = rightkit_agent_engine_storage::ProjectionUpdate {
        run_id: &approval.run_id,
        node: Some((
            &approval.node_id,
            if decision_state == "approved" {
                "succeeded"
            } else {
                "failed"
            },
        )),
        node_attempt: Some(node.attempt),
        ..Default::default()
    };
    let binding = rightkit_agent_engine_storage::WorkflowApprovalDecision {
        approval_id: &approval_id,
        decision_id: &command_id,
        actor: &actor,
        role: &approval.role,
        state: decision_state,
        now_unix_ms: now_ms,
        version_id: &approval.version_id,
        inputs_hash: &approval.inputs_hash,
        outputs_hash: &approval.outputs_hash,
        artifact_refs_json: &approval.artifact_refs_json,
        capabilities_json: &approval.capabilities_json,
        effect_request_hash: &approval.effect_request_hash,
    };
    rightkit_agent_engine_storage::WorkflowJournalWriter::new(storage.conn())
        .apply_approval_decision(
            &snapshot,
            &node_command,
            &command,
            &event,
            &projection,
            &binding,
            None,
        )
        .map_err(WorkflowApiError::from)?;
    Ok(Json(
        json!({"id": id, "approvalId": approval_id, "decision": decision, "state": decision_state, "decidedAt": now}),
    ))
}

pub(super) async fn stream_events(
    State(state): State<AutomationCtx>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, WorkflowApiError> {
    let wf = workflow_state(&state)?;
    ensure_enabled(wf)?;
    let storage_handle = wf.storage.clone();
    let storage = storage_handle.lock().await;
    let repo = WorkflowRepository::new(storage.conn());
    let after_seq = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(0)
        .max(0);
    let events = repo
        .list_journal(&id, after_seq, 1000)
        .map_err(WorkflowApiError::from)?;
    if events.is_empty()
        && repo
            .find_run(&id)
            .map_err(WorkflowApiError::from)?
            .is_none()
    {
        return Err(WorkflowApiError::not_found(format!("run {id}")));
    }
    drop(storage);
    let initial = events.into_iter().map(sse_event).collect::<VecDeque<_>>();
    let stream = stream::unfold(
        (
            storage_handle,
            id,
            after_seq,
            initial,
            tokio::time::interval(Duration::from_secs(1)),
        ),
        |(storage, run_id, mut cursor, mut pending, mut poll)| async move {
            loop {
                if let Some(event) = pending.pop_front() {
                    return Some((Ok(event), (storage, run_id, cursor, pending, poll)));
                }
                poll.tick().await;
                let guard = storage.lock().await;
                let repo = WorkflowRepository::new(guard.conn());
                let rows = repo.list_journal(&run_id, cursor, 1000).unwrap_or_default();
                drop(guard);
                if let Some(last) = rows.last() {
                    cursor = last.seq;
                }
                pending.extend(rows.into_iter().map(sse_event));
            }
        },
    );
    Ok(Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("heartbeat"),
    ))
}

pub(super) fn sse_event(row: rightkit_agent_engine_storage::WorkflowJournalRow) -> Event {
    Event::default().id(row.seq.to_string()).event(row.event_kind.clone()).data(json!({"runId": row.run_id, "seq": row.seq, "revision": row.revision, "eventKind": row.event_kind, "payload": serde_json::from_str::<Value>(&redact_event_payload(&row.payload_json)).unwrap_or(Value::Null)}).to_string())
}

// ─── OpenAPI ─────────────────────────────────────────────────────────────────

pub(super) async fn openapi_handler() -> Json<Value> {
    Json(openapi_v1_schema())
}

#[cfg(test)]
mod mount_tests {
    use tower::ServiceExt as _;

    #[tokio::test]
    async fn workflow_routes_are_served_once_without_a_v1_copy() {
        let router = super::router().with_state(crate::scratch_ctx());
        let status = |path: &'static str| {
            let router = router.clone();
            async move {
                let request = axum::http::Request::get(path)
                    .body(axum::body::Body::empty())
                    .expect("request");
                router.oneshot(request).await.expect("response").status()
            }
        };
        assert_ne!(
            status("/workflows").await,
            axum::http::StatusCode::NOT_FOUND
        );
        assert_eq!(
            status("/v1/workflows").await,
            axum::http::StatusCode::NOT_FOUND
        );
    }
}
