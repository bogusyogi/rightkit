// Request and response schemas for the routes that `endpoints/group_17_served.rs` lists (the
// accounts, clients, file-system watch, execution terminal lease and workflow control-plane
// routes, and a few single routes). The arms in `request_schemas.rs` and `response_schemas.rs`
// call these helpers. Each helper states the shape its handler writes or reads; a field that a
// handler can omit is left out of `required`, and no schema closes `additionalProperties` unless
// the handler's own type does (`deny_unknown_fields`).

use super::*;

pub(super) fn sv_str() -> Value {
    json!({"type": "string"})
}

pub(super) fn sv_str_or_null() -> Value {
    json!({"type": ["string", "null"]})
}

pub(super) fn sv_int() -> Value {
    json!({"type": "integer"})
}

pub(super) fn sv_int_or_null() -> Value {
    json!({"type": ["integer", "null"]})
}

pub(super) fn sv_bool() -> Value {
    json!({"type": "boolean"})
}

pub(super) fn sv_object(required: &[&str], properties: Value) -> Value {
    json!({"type": "object", "required": required, "properties": properties})
}

pub(super) fn sv_start_upload_request() -> Value {
    json!({"type": "object", "required": ["size", "sha256", "mimeType"],
        "properties": {"size": sv_int(), "sha256": sv_str(), "mimeType": sv_str()},
        "additionalProperties": false})
}

pub(super) fn sv_upload_chunk_request() -> Value {
    json!({"type": "string", "format": "binary"})
}

pub(super) fn sv_upload_status_response() -> Value {
    sv_object(
        &["uploadId", "size", "offset", "committed", "chunkMaxBytes"],
        json!({"uploadId": sv_str(), "size": sv_int(), "offset": sv_int(),
            "committed": sv_bool(), "chunkMaxBytes": sv_int()}),
    )
}

pub(super) fn sv_upload_abort_response() -> Value {
    sv_object(
        &["uploadId", "aborted"],
        json!({"uploadId": sv_str(), "aborted": sv_bool()}),
    )
}

/// A body-less route: the handler reads no body and the route answers 204 No Content.
pub(super) fn sv_no_content_response() -> Value {
    json!({"type": "object", "description": "No body: the route answers 204 No Content."})
}

/// A POST that reads no body: the request schema is an empty object.
pub(super) fn sv_empty_request() -> Value {
    json!({"type": "object"})
}

pub(super) fn sv_ok_response() -> Value {
    sv_object(&["ok"], json!({"ok": {"type": "boolean"}}))
}

pub(super) fn sv_items_response(item: Value) -> Value {
    sv_object(
        &["items"],
        json!({"items": {"type": "array", "items": item}}),
    )
}

pub(super) fn sv_paged_items_response(item: Value, cursor: Value) -> Value {
    sv_object(
        &["items", "nextCursor"],
        json!({"items": {"type": "array", "items": item}, "nextCursor": cursor}),
    )
}

// ---- accounts (`api_accounts.rs`) ----

pub(super) fn sv_account_view() -> Value {
    sv_object(
        &[
            "id",
            "kind",
            "label",
            "provider",
            "email",
            "organization",
            "fingerprint",
            "ready",
            "source",
            "folder",
        ],
        json!({
            "id": sv_str(),
            "kind": {"type": "string", "enum": ["subscription", "api_key"]},
            "label": sv_str(),
            "provider": sv_str(),
            "email": sv_str_or_null(),
            "organization": sv_str_or_null(),
            "fingerprint": sv_str_or_null(),
            "ready": sv_bool(),
            "source": {"type": "string", "enum": ["managed", "linked", "api_key"]},
            "folder": sv_str_or_null(),
            "platform": {"type": "string", "enum": ["bedrock", "vertex"]}
        }),
    )
}

pub(super) fn sv_accounts_list_response() -> Value {
    sv_object(
        &["accounts"],
        json!({"accounts": {"type": "array", "items": sv_account_view()}}),
    )
}

pub(super) fn sv_add_api_key_account_request() -> Value {
    sv_object(
        &["label", "provider", "apiKey"],
        json!({"label": sv_str(), "provider": sv_str(), "apiKey": sv_str()}),
    )
}

pub(super) fn sv_add_api_key_account_response() -> Value {
    json!({
        "type": "object", "required": ["account"],
        "properties": {"account": {"oneOf": [sv_account_view(), {"type": "null"}]}}
    })
}

pub(super) fn sv_account_selection_response() -> Value {
    sv_object(
        &["accountId", "source", "from", "account", "unavailable"],
        json!({
            "accountId": sv_str_or_null(),
            "source": {"type": "string", "enum": ["session", "project", "none"]},
            "from": {"type": ["string", "null"], "enum": ["session", "project", null]},
            "account": {"oneOf": [sv_account_view(), {"type": "null"}]},
            "unavailable": sv_bool()
        }),
    )
}

pub(super) fn sv_session_account_request() -> Value {
    sv_object(
        &[],
        json!({
            "accountId": sv_str_or_null(),
            "threadStarted": {"type": ["boolean", "null"]}
        }),
    )
}

pub(super) fn sv_project_default_account_request() -> Value {
    sv_object(
        &["project"],
        json!({"project": sv_str(), "accountId": sv_str_or_null()}),
    )
}

// ---- client presence (`api_clients.rs`) ----

pub(super) fn sv_attach_client_request() -> Value {
    sv_object(
        &["kind", "pid"],
        json!({
            "kind": {"type": "string", "examples": ["app", "cli"]},
            "pid": sv_int(),
            "label": sv_str_or_null(),
            "hostingClient": sv_bool()
        }),
    )
}

pub(super) fn sv_attach_client_response() -> Value {
    sv_object(
        &["clientId", "heartbeatSeconds", "expirySeconds"],
        json!({"clientId": sv_str(), "heartbeatSeconds": sv_int(), "expirySeconds": sv_int()}),
    )
}

pub(super) fn sv_clients_list_response() -> Value {
    sv_object(
        &["clients"],
        json!({"clients": {"type": "array", "items": sv_object(
            &["clientId", "kind", "pid", "hostingClient", "attachedAt", "lastSeenAt"],
            json!({
                "clientId": sv_str(), "kind": sv_str(), "pid": sv_int(),
                "hostingClient": sv_bool(), "attachedAt": sv_str(), "lastSeenAt": sv_str(),
                "label": sv_str()
            }),
        )}}),
    )
}

// ---- file-system watches (`api_fs_watch.rs`) ----

pub(super) fn sv_fs_watch_request() -> Value {
    sv_object(
        &["watchId", "path"],
        json!({"watchId": sv_str(), "path": sv_str(), "recursive": sv_bool()}),
    )
}

pub(super) fn sv_fs_watch_response() -> Value {
    sv_object(&["path"], json!({"path": sv_str()}))
}

pub(super) fn sv_fs_unwatch_response() -> Value {
    json!({"type": "object", "properties": {}})
}

pub(super) fn sv_fs_watch_poll_response() -> Value {
    sv_object(
        &["events"],
        json!({"events": {"type": "array", "items": sv_object(
            &["watchId", "changedPaths"],
            json!({"watchId": sv_str(), "changedPaths": {"type": "array", "items": sv_str()}}),
        )}}),
    )
}

// ---- single routes ----

pub(super) fn sv_adapt_proposal_request() -> Value {
    let evidence = json!({"type": "array", "items": sv_object(
        &["kind", "reference"],
        json!({
            "kind": {"type": "string", "enum": ["user_correction", "evaluator_outcome", "detector_result", "recurrence_measurement", "explicit_reference"]},
            "reference": sv_str()
        }),
    )});
    sv_object(
        &[
            "contract_version",
            "proposal_id",
            "intervention_target",
            "expected_base_digest",
            "mutation_kind",
            "delta",
            "evidence",
            "approval",
            "supersedes",
        ],
        json!({
            "contract_version": sv_str(),
            "proposal_id": sv_str(),
            "intervention_target": sv_object(
                &["surface", "subject"],
                json!({
                    "surface": {"type": "string", "enum": ["skill", "procedure", "system_prompt", "tool_description", "documentation_policy"]},
                    "subject": sv_str(),
                    "base_guidance_id": sv_str_or_null()
                }),
            ),
            "expected_base_digest": sv_str(),
            "mutation_kind": {"type": "string", "enum": ["refine", "append"]},
            "delta": {
                "type": "object", "required": ["type"],
                "properties": {
                    "type": {"type": "string", "enum": ["refine_section", "append_record"]},
                    "section_id": sv_str(), "replacement": sv_str(),
                    "content": sv_str(), "rationale": sv_str()
                }
            },
            "evidence": evidence,
            "approval": sv_object(
                &["approval_id", "action", "approved_by", "approved_at_utc"],
                json!({
                    "approval_id": sv_str(),
                    "action": {"type": "string", "enum": ["approve_remediation", "approve_regression_case"]},
                    "approved_by": sv_str(), "approved_at_utc": sv_str()
                }),
            ),
            "attribution": {"oneOf": [
                sv_object(
                    &["attribution_id", "attributed_subject", "evidence_refs"],
                    json!({"attribution_id": sv_str(), "attributed_subject": sv_str(), "evidence_refs": {"type": "array", "items": {"type": "object"}}}),
                ),
                {"type": "null"}
            ]},
            "supersedes": {"type": "array", "items": sv_str()}
        }),
    )
}

pub(super) fn sv_adapt_application_receipt_response() -> Value {
    sv_object(
        &["receipt_id", "proposal_id", "surface", "subject", "outcome"],
        json!({
            "receipt_id": sv_str(),
            "proposal_id": sv_str(),
            "surface": {"type": "string", "enum": ["skill", "procedure", "system_prompt", "tool_description", "documentation_policy"]},
            "subject": sv_str(),
            "outcome": {
                "type": "object", "required": ["outcome"],
                "properties": {"outcome": {"type": "string", "enum": ["applied", "rejected"]}}
            }
        }),
    )
}

pub(super) fn sv_delegation_request() -> Value {
    json!({
        "type": "object",
        "required": ["correlationId", "idempotencyId", "principal", "workspaceRoot", "intent", "effectCeiling"],
        "properties": {
            "correlationId": sv_str(),
            "idempotencyId": sv_str(),
            "principal": {
                "type": "object", "required": ["id", "deviceId"],
                "properties": {"id": sv_str(), "deviceId": sv_str()},
                "additionalProperties": false
            },
            "workspaceRoot": {"type": "string", "description": "An absolute path."},
            "intent": sv_str(),
            "effectCeiling": {"type": "string", "enum": ["read_only", "ask"]},
            "limits": {
                "type": "object",
                "properties": {
                    "maxCalls": {"type": ["integer", "null"], "minimum": 1},
                    "maxSeconds": {"type": ["integer", "null"], "minimum": 1},
                    "maxConcurrency": {"type": ["integer", "null"], "minimum": 1}
                },
                "additionalProperties": false
            }
        },
        "additionalProperties": false
    })
}

pub(super) fn sv_delegation_receipt_response() -> Value {
    sv_object(
        &[
            "schemaVersion",
            "receiptId",
            "correlationId",
            "idempotencyId",
            "sessionId",
            "status",
            "startedAt",
            "principal",
            "workspaceRoot",
            "effectCeiling",
            "limits",
            "heldEffects",
            "result",
        ],
        json!({
            "schemaVersion": sv_str(),
            "receiptId": sv_str(),
            "correlationId": sv_str(),
            "idempotencyId": sv_str(),
            "sessionId": sv_str(),
            "status": {"type": "string", "enum": ["started"]},
            "startedAt": sv_str(),
            "principal": sv_object(&["id", "deviceId"], json!({"id": sv_str(), "deviceId": sv_str()})),
            "workspaceRoot": sv_str(),
            "effectCeiling": sv_str(),
            "limits": sv_object(
                &["declared", "enforced"],
                json!({
                    "declared": {"type": "object"},
                    "enforced": sv_object(
                        &["maxCalls", "maxSeconds", "maxConcurrency"],
                        json!({"maxCalls": sv_bool(), "maxSeconds": sv_bool(), "maxConcurrency": sv_bool()}),
                    )
                }),
            ),
            "heldEffects": sv_object(
                &["pending", "settledBy"],
                json!({"pending": sv_str(), "settledBy": sv_str()}),
            ),
            "result": sv_str()
        }),
    )
}

pub(super) fn sv_qualification_matrix_request() -> Value {
    sv_object(
        &["sessionId"],
        json!({"sessionId": sv_str(), "capabilities": {"type": "array", "items": sv_str()}}),
    )
}

pub(super) fn sv_qualification_matrix_response() -> Value {
    sv_object(
        &[
            "schema",
            "matrixVersion",
            "executionPath",
            "hostMode",
            "sessionId",
            "sampledAt",
            "cases",
            "passed",
        ],
        json!({
            "schema": sv_str(),
            "matrixVersion": {},
            "executionPath": sv_str(),
            "hostMode": sv_str(),
            "sessionId": sv_str(),
            "sampledAt": sv_str(),
            "cases": {"type": "array", "items": sv_object(
                &["id", "capability", "arguments", "expected", "outcome", "passed", "reason", "executionPath", "permissionOnly"],
                json!({
                    "id": sv_str(), "capability": sv_str(), "arguments": sv_str(),
                    "expected": sv_str_or_null(),
                    "outcome": {"type": "string", "enum": ["allowed", "denied", "rejected", "unavailable", "approval-required"]},
                    "passed": {"type": ["boolean", "null"]},
                    "reason": sv_str(), "executionPath": sv_str(), "permissionOnly": sv_bool()
                }),
            )},
            "passed": sv_bool()
        }),
    )
}

pub(super) fn sv_denials_response() -> Value {
    sv_object(
        &["denials", "total", "limit", "offset"],
        json!({
            "denials": {"type": "array", "items": sv_object(
                &["tool", "reason", "session", "at"],
                json!({"tool": sv_str(), "reason": sv_str(), "session": sv_str(), "at": sv_str(), "correlation": sv_str()}),
            )},
            "total": sv_int(), "limit": sv_int(), "offset": sv_int()
        }),
    )
}

pub(super) fn sv_capability_discovery_response() -> Value {
    sv_object(
        &[
            "schemaVersion",
            "workspaceRoot",
            "entryCount",
            "contextBytes",
            "compactIndex",
            "entries",
            "discoveryGrantsAuthority",
        ],
        json!({
            "schemaVersion": sv_int(),
            "workspaceRoot": sv_str(),
            "entryCount": sv_int(),
            "contextBytes": sv_int(),
            "compactIndex": {"type": "array", "items": sv_object(
                &["id", "contextBytes"],
                json!({
                    "id": sv_str(), "description": {}, "effectClass": {}, "trust": {},
                    "contextBytes": sv_int()
                }),
            )},
            "entries": {"type": "array", "items": {"type": "object"}},
            "discoveryGrantsAuthority": {"type": "boolean", "enum": [false]}
        }),
    )
}

pub(super) fn sv_push_event_response() -> Value {
    sv_object(
        &[
            "eventId",
            "sessionId",
            "kind",
            "createdAtMs",
            "session",
            "pending",
        ],
        json!({
            "eventId": sv_str(), "sessionId": sv_str(), "kind": {},
            "createdAtMs": sv_int(), "session": sv_str(), "pending": sv_str()
        }),
    )
}

pub(super) fn sv_provider_extensions_response() -> Value {
    json!({"type": "array", "items": sv_object(
        &["id", "displayName", "version", "source", "endpointOrigin", "protocol", "authResolver", "authDeclaration", "models", "health", "healthProbe"],
        json!({
            "id": sv_str(), "displayName": sv_str(), "version": sv_str(),
            "source": {"type": "string", "enum": ["extension"]},
            "endpointOrigin": {}, "protocol": {},
            "authResolver": sv_str(), "authDeclaration": {},
            "models": {}, "health": sv_str(), "healthProbe": {}
        }),
    )})
}

// ---- execution terminal lease (`api_execution/process_handlers.rs`) ----

pub(super) fn sv_lease_properties() -> Value {
    json!({
        "leaseEpoch": {"type": "integer", "minimum": 0},
        "nextInputSequence": {"type": "integer", "minimum": 0},
        "lastAckedInputSequence": {"type": "integer", "minimum": 0}
    })
}

pub(super) fn sv_attach_execution_process_request() -> Value {
    sv_object(
        &[],
        json!({"reconcileUnacknowledgedInput": {"type": ["string", "null"], "enum": ["delivered", "lost", null]}}),
    )
}

pub(super) fn sv_attach_execution_process_response() -> Value {
    let mut properties = sv_lease_properties();
    properties["process"] = json!({"$ref": "#/components/schemas/ExecutionProcessRow"});
    properties["unacknowledgedInput"] = json!({});
    sv_object(
        &[
            "process",
            "leaseEpoch",
            "nextInputSequence",
            "lastAckedInputSequence",
            "unacknowledgedInput",
        ],
        properties,
    )
}

pub(super) fn sv_execution_lease_response() -> Value {
    let mut properties = sv_lease_properties();
    properties["processId"] = sv_str();
    properties["attached"] = sv_bool();
    sv_object(
        &[
            "processId",
            "leaseEpoch",
            "nextInputSequence",
            "lastAckedInputSequence",
        ],
        properties,
    )
}

pub(super) fn sv_ack_execution_process_request() -> Value {
    sv_object(
        &["leaseEpoch", "sequence"],
        json!({"leaseEpoch": {"type": "integer", "minimum": 0}, "sequence": {"type": "integer", "minimum": 0}}),
    )
}

// ---- workflow control plane (`api_workflows/routes.rs`; rows are `rightkit-agent-engine-storage`) ----

pub(super) fn sv_wf_definition() -> Value {
    sv_object(
        &["id", "name", "sourceKind", "createdAt", "updatedAt"],
        json!({"id": sv_str(), "name": sv_str(), "sourceKind": sv_str(), "createdAt": sv_str(), "updatedAt": sv_str()}),
    )
}

pub(super) fn sv_wf_version() -> Value {
    sv_object(
        &[
            "id",
            "workflowId",
            "versionNumber",
            "contentHash",
            "definitionJson",
            "compiledPlanJson",
            "publicationState",
            "createdAt",
            "publishedAt",
            "createdBy",
            "notes",
        ],
        json!({
            "id": sv_str(), "workflowId": sv_str(), "versionNumber": sv_int(),
            "contentHash": sv_str(), "definitionJson": sv_str(), "compiledPlanJson": sv_str(),
            "publicationState": sv_str(), "createdAt": sv_str(), "publishedAt": sv_str_or_null(),
            "createdBy": sv_str(), "notes": sv_str()
        }),
    )
}

pub(super) fn sv_wf_run_summary() -> Value {
    sv_object(
        &[
            "id",
            "workflowId",
            "workflowVersionId",
            "lifecyclePhase",
            "lifecycleRevision",
            "startedAt",
            "terminalAt",
        ],
        json!({
            "id": sv_str(), "workflowId": sv_str(), "workflowVersionId": sv_str(),
            "lifecyclePhase": sv_str(), "lifecycleRevision": sv_int(),
            "startedAt": sv_str(), "terminalAt": sv_str_or_null()
        }),
    )
}

pub(super) fn sv_wf_run() -> Value {
    let mut run = sv_wf_run_summary();
    run["properties"]["terminalFailureClass"] = sv_str_or_null();
    run["required"] = json!([
        "id",
        "workflowId",
        "workflowVersionId",
        "lifecyclePhase",
        "lifecycleRevision",
        "startedAt",
        "terminalAt",
        "terminalFailureClass"
    ]);
    run
}

pub(super) fn sv_wf_trigger_row() -> Value {
    sv_object(
        &[
            "id",
            "workflow_id",
            "kind",
            "enabled",
            "cron_expression",
            "timezone",
            "version_pin",
            "dedupe_key",
            "overlap_policy",
            "misfire_policy",
            "concurrency_cap",
            "next_fire_at_unix_ms",
            "revision",
            "created_at",
            "updated_at",
        ],
        json!({
            "id": sv_str(), "workflow_id": sv_str(),
            "kind": {"type": "string", "enum": ["manual", "one_time", "cron", "webhook", "github", "internal_event"]},
            "enabled": sv_bool(), "cron_expression": sv_str_or_null(), "timezone": sv_str_or_null(),
            "version_pin": sv_str_or_null(), "dedupe_key": sv_str_or_null(),
            "overlap_policy": sv_str(), "misfire_policy": sv_str(), "concurrency_cap": sv_int(),
            "next_fire_at_unix_ms": sv_int_or_null(), "revision": sv_int(),
            "created_at": sv_str(), "updated_at": sv_str()
        }),
    )
}

pub(super) fn sv_wf_occurrence_row() -> Value {
    sv_object(
        &[
            "id",
            "trigger_id",
            "trigger_event_id",
            "nominal_at_unix_ms",
            "decision",
            "decision_reason",
            "selected_version_id",
            "concurrency_key",
            "dedupe_key",
            "created_at",
        ],
        json!({
            "id": sv_str(), "trigger_id": sv_str(), "trigger_event_id": sv_str_or_null(),
            "nominal_at_unix_ms": sv_int(),
            "decision": {"type": "string", "enum": ["admitted", "skipped", "coalesced", "queued", "replaced", "rejected"]},
            "decision_reason": sv_str(), "selected_version_id": sv_str_or_null(),
            "concurrency_key": sv_str_or_null(), "dedupe_key": sv_str(), "created_at": sv_str()
        }),
    )
}

pub(super) fn sv_wf_approval_row() -> Value {
    sv_object(
        &[
            "id",
            "run_id",
            "node_id",
            "version_id",
            "inputs_hash",
            "outputs_hash",
            "artifact_refs_json",
            "capabilities_json",
            "effect_request_hash",
            "expires_at_unix_ms",
            "role",
            "one_shot",
            "state",
            "decision_id",
            "decision_actor",
            "decision_reason",
            "decision_signature",
            "decided_at_unix_ms",
            "created_at",
            "updated_at",
        ],
        json!({
            "id": sv_str(), "run_id": sv_str(), "node_id": sv_str(), "version_id": sv_str(),
            "inputs_hash": sv_str(), "outputs_hash": sv_str(), "artifact_refs_json": sv_str(),
            "capabilities_json": sv_str(), "effect_request_hash": sv_str(),
            "expires_at_unix_ms": sv_int(), "role": sv_str(), "one_shot": sv_bool(),
            "state": {"type": "string", "enum": ["requested", "approved", "rejected", "expired", "invalidated", "cancelled"]},
            "decision_id": sv_str_or_null(), "decision_actor": sv_str_or_null(),
            "decision_reason": sv_str_or_null(), "decision_signature": sv_str_or_null(),
            "decided_at_unix_ms": sv_int_or_null(), "created_at": sv_str(), "updated_at": sv_str()
        }),
    )
}

pub(super) fn sv_wf_effect_row() -> Value {
    sv_object(
        &[
            "id",
            "run_id",
            "node_id",
            "adapter",
            "operation",
            "destination_hash",
            "payload_hash",
            "idempotency_key",
            "state",
            "attempt_count",
            "max_attempts",
            "receipt_json",
            "outcome_json",
            "reconciliation_json",
            "failure_json",
            "requested_at_unix_ms",
            "ttl_unix_ms",
            "created_at",
            "updated_at",
        ],
        json!({
            "id": sv_str(), "run_id": sv_str(), "node_id": sv_str(), "adapter": sv_str(),
            "operation": sv_str(), "destination_hash": sv_str(), "payload_hash": sv_str(),
            "idempotency_key": sv_str(),
            "state": {"type": "string", "enum": ["planned", "awaiting_approval", "dispatching", "confirmed", "failed", "outcome_unknown", "reconciling", "cancelled"]},
            "attempt_count": sv_int(), "max_attempts": sv_int(),
            "receipt_json": sv_str_or_null(), "outcome_json": sv_str_or_null(),
            "reconciliation_json": sv_str_or_null(), "failure_json": sv_str_or_null(),
            "requested_at_unix_ms": sv_int(), "ttl_unix_ms": sv_int(),
            "created_at": sv_str(), "updated_at": sv_str()
        }),
    )
}

pub(super) fn sv_wf_attempt_row() -> Value {
    sv_object(
        &[
            "id",
            "run_id",
            "node_id",
            "attempt",
            "lease_fence",
            "state",
            "started_at",
            "finished_at",
        ],
        json!({
            "id": sv_str(), "run_id": sv_str(), "node_id": sv_str(), "attempt": sv_int(),
            "lease_fence": sv_int(), "state": sv_str(), "started_at": sv_str(),
            "finished_at": sv_str_or_null()
        }),
    )
}

pub(super) fn sv_wf_evidence_row() -> Value {
    sv_object(
        &[
            "id",
            "run_id",
            "node_id",
            "kind",
            "content_hash",
            "artifact_ref",
            "created_at",
        ],
        json!({
            "id": sv_str(), "run_id": sv_str(), "node_id": sv_str_or_null(), "kind": sv_str(),
            "content_hash": sv_str(), "artifact_ref": sv_str_or_null(), "created_at": sv_str()
        }),
    )
}

pub(super) fn sv_wf_node_state_row() -> Value {
    sv_object(
        &[
            "run_id",
            "node_id",
            "phase",
            "attempt",
            "lease_holder",
            "lease_expires_at",
            "last_reducer_revision",
            "last_event_seq",
            "last_failure_class",
            "last_updated_at",
        ],
        json!({
            "run_id": sv_str(), "node_id": sv_str(), "phase": sv_str(), "attempt": sv_int(),
            "lease_holder": sv_str_or_null(), "lease_expires_at": sv_str_or_null(),
            "last_reducer_revision": sv_int(), "last_event_seq": sv_int(),
            "last_failure_class": sv_str_or_null(), "last_updated_at": sv_str()
        }),
    )
}

pub(super) fn sv_wf_import_row() -> Value {
    sv_object(
        &[
            "id",
            "raw_artifact_ref",
            "content_hash",
            "signature_status",
            "manifest_json",
            "state",
            "reviewer",
            "reason",
            "created_at",
            "reviewed_at",
        ],
        json!({
            "id": sv_str(), "raw_artifact_ref": sv_str(), "content_hash": sv_str(),
            "signature_status": sv_str(), "manifest_json": sv_str(), "state": sv_str(),
            "reviewer": sv_str_or_null(), "reason": sv_str(), "created_at": sv_str(),
            "reviewed_at": sv_str_or_null()
        }),
    )
}

pub(super) fn sv_wf_promotion_receipt_row() -> Value {
    sv_object(
        &[
            "proposal_id",
            "approver",
            "benchmark_id",
            "activation_id",
            "rollback_id",
            "monitoring_id",
            "state",
            "created_at",
            "updated_at",
        ],
        json!({
            "proposal_id": sv_str(), "approver": sv_str(), "benchmark_id": sv_str(),
            "activation_id": sv_str(), "rollback_id": sv_str(), "monitoring_id": sv_str(),
            "state": sv_str(), "created_at": sv_str(), "updated_at": sv_str()
        }),
    )
}

pub(super) fn sv_wf_journal_item() -> Value {
    sv_object(
        &[
            "runId",
            "seq",
            "revision",
            "eventKind",
            "nodeId",
            "payloadJson",
            "createdAt",
        ],
        json!({
            "runId": sv_str(), "seq": sv_int(), "revision": sv_int(), "eventKind": sv_str(),
            "nodeId": sv_str_or_null(), "payloadJson": sv_str(), "createdAt": sv_str()
        }),
    )
}

pub(super) fn sv_wf_inbox_item() -> Value {
    sv_object(
        &[
            "id",
            "kind",
            "state",
            "severity",
            "title",
            "summary",
            "runId",
            "nodeId",
            "effectId",
            "approvalId",
            "deepLink",
            "createdAt",
            "updatedAt",
        ],
        json!({
            "id": sv_str(), "kind": sv_str(), "state": sv_str(), "severity": sv_str(),
            "title": sv_str(), "summary": sv_str(), "runId": sv_str_or_null(),
            "nodeId": sv_str_or_null(), "effectId": sv_str_or_null(),
            "approvalId": sv_str_or_null(), "deepLink": {}, "createdAt": sv_str(),
            "updatedAt": sv_str()
        }),
    )
}

pub(super) fn sv_wf_mcp_task() -> Value {
    sv_object(
        &[
            "taskId",
            "status",
            "runId",
            "title",
            "createdAtUnixMs",
            "lastUpdatedAtUnixMs",
        ],
        json!({
            "taskId": sv_str(),
            "status": {"type": "string", "enum": ["working", "input_required", "completed", "failed", "cancelled"]},
            "runId": sv_str(), "title": sv_str(),
            "createdAtUnixMs": sv_int(), "lastUpdatedAtUnixMs": sv_int()
        }),
    )
}

pub(super) fn sv_wf_create_request() -> Value {
    sv_object(
        &["name"],
        json!({"name": sv_str(), "definition": {"type": "object", "description": "The workflow authoring source; nodes and edges."}}),
    )
}

pub(super) fn sv_wf_create_response() -> Value {
    sv_object(
        &[
            "id",
            "name",
            "versionId",
            "contentHash",
            "publicationState",
            "createdAt",
        ],
        json!({
            "id": sv_str(), "name": sv_str(), "versionId": sv_str(), "contentHash": sv_str(),
            "publicationState": sv_str(), "createdAt": sv_str()
        }),
    )
}

pub(super) fn sv_wf_start_run_request() -> Value {
    sv_object(
        &[],
        json!({"version_id": sv_str_or_null(), "input": {"description": "Any JSON value, passed to the run."}}),
    )
}

pub(super) fn sv_wf_start_run_response() -> Value {
    sv_object(
        &[
            "id",
            "workflowId",
            "workflowVersionId",
            "lifecyclePhase",
            "lifecycleRevision",
            "startedAt",
        ],
        json!({
            "id": sv_str(), "workflowId": sv_str(), "workflowVersionId": sv_str(),
            "lifecyclePhase": sv_str(), "lifecycleRevision": sv_int(), "startedAt": sv_str()
        }),
    )
}

pub(super) fn sv_wf_validate_version_response() -> Value {
    sv_object(
        &["workflowId", "versionId", "valid", "diagnostics"],
        json!({
            "workflowId": sv_str(), "versionId": sv_str(), "valid": sv_bool(),
            "contentHash": sv_str(), "compiledPlan": {},
            "diagnostics": {"type": "array", "items": {"type": "object"}}
        }),
    )
}

pub(super) fn sv_wf_publish_version_response() -> Value {
    sv_object(
        &["workflowId", "versionId", "publicationState", "publishedAt"],
        json!({"workflowId": sv_str(), "versionId": sv_str(), "publicationState": sv_str(), "publishedAt": sv_str()}),
    )
}

pub(super) fn sv_wf_run_command_response() -> Value {
    sv_object(
        &[
            "id",
            "workflowId",
            "workflowVersionId",
            "lifecyclePhase",
            "lifecycleRevision",
        ],
        json!({
            "id": sv_str(), "workflowId": sv_str(), "workflowVersionId": sv_str(),
            "lifecyclePhase": sv_str(), "lifecycleRevision": sv_int()
        }),
    )
}

pub(super) fn sv_wf_trigger_request() -> Value {
    sv_object(
        &["kind"],
        json!({
            "kind": {"type": "string", "enum": ["manual", "one_time", "cron", "webhook", "github", "internal_event"]},
            "enabled": sv_bool(),
            "cron_expression": {"type": ["string", "null"], "description": "Required for `cron`, refused for every other kind."},
            "timezone": {"type": ["string", "null"], "description": "An IANA zone; required for `cron`, refused for every other kind."},
            "version_pin": {"type": ["string", "null"], "description": "A published version of the workflow; the route refuses a trigger without one."},
            "overlap_policy": {"type": "string", "enum": ["allow", "queue", "forbid"], "default": "queue"},
            "misfire_policy": {"type": "string", "enum": ["skip", "coalesce", "bounded_catchup"], "default": "skip"},
            "concurrency_cap": {"type": "integer", "minimum": 1, "maximum": 1024, "default": 1},
            "dst_policy": {"type": "string", "enum": ["skip_gap", "earlier", "later"], "default": "skip_gap"}
        }),
    )
}

pub(super) fn sv_wf_trigger_patch_request() -> Value {
    sv_object(&["enabled"], json!({"enabled": sv_bool()}))
}

pub(super) fn sv_wf_trigger_patch_response() -> Value {
    sv_object(
        &["id", "enabled", "updatedAt"],
        json!({"id": sv_str(), "enabled": sv_bool(), "updatedAt": sv_str()}),
    )
}

pub(super) fn sv_wf_occurrence_admission_response() -> Value {
    sv_object(
        &["occurrence", "runId", "duplicate"],
        json!({"occurrence": sv_wf_occurrence_row(), "runId": sv_str_or_null(), "duplicate": sv_bool()}),
    )
}

pub(super) fn sv_wf_inbox_decision_request() -> Value {
    sv_object(
        &["decision"],
        json!({"decision": {"type": "string", "enum": ["approved", "denied"]}}),
    )
}

pub(super) fn sv_wf_inbox_decision_response() -> Value {
    sv_object(
        &["id", "approvalId", "decision", "state", "decidedAt"],
        json!({
            "id": sv_str(), "approvalId": sv_str(),
            "decision": {"type": "string", "enum": ["approved", "denied"]},
            "state": {"type": "string", "enum": ["approved", "rejected"]},
            "decidedAt": sv_str()
        }),
    )
}

pub(super) fn sv_wf_import_request() -> Value {
    sv_object(
        &["rawArtifactRef", "package"],
        json!({
            "rawArtifactRef": sv_str(),
            "package": sv_object(
                &["manifest", "payload", "checksum_sha256"],
                json!({
                    "manifest": sv_object(
                        &["name", "version", "content_hash", "intended_state", "declared_capabilities", "schema_version", "declared_effects", "signing_key_id"],
                        json!({
                            "name": sv_str(), "version": sv_str(), "content_hash": sv_str(),
                            "intended_state": {"type": "string", "enum": ["Draft", "Published", "Retired"]},
                            "declared_capabilities": {},
                            "schema_version": sv_int(),
                            "declared_effects": {"type": "array", "items": sv_str()},
                            "signing_key_id": sv_str()
                        }),
                    ),
                    "payload": {"type": "array", "items": {"type": "integer", "minimum": 0, "maximum": 255}},
                    "signature": {"type": ["array", "null"], "items": {"type": "integer", "minimum": 0, "maximum": 255}},
                    "checksum_sha256": sv_str()
                }),
            )
        }),
    )
}

pub(super) fn sv_wf_import_response() -> Value {
    sv_object(
        &["id", "state", "signatureStatus", "reason"],
        json!({
            "id": sv_str(), "state": sv_str(),
            "signatureStatus": {"type": "string", "enum": ["verified", "rejected"]},
            "reason": sv_str()
        }),
    )
}

pub(super) fn sv_wf_import_review_request() -> Value {
    sv_object(
        &["reviewer", "reason"],
        json!({"reviewer": sv_str(), "reason": sv_str()}),
    )
}

pub(super) fn sv_wf_import_review_response() -> Value {
    sv_object(
        &["id", "state", "reviewed"],
        json!({"id": sv_str(), "state": sv_str(), "reviewed": sv_bool()}),
    )
}

pub(super) fn sv_wf_optimization_request() -> Value {
    sv_object(
        &[
            "workflowId",
            "baseVersionId",
            "candidateDefinition",
            "changeKind",
            "diffSummary",
            "proposedBy",
            "benchmarkId",
            "evidence",
        ],
        json!({
            "workflowId": sv_str(), "baseVersionId": sv_str(),
            "candidateDefinition": {"type": "object"},
            "changeKind": {"description": "A workflow proposal kind, serialized as a tagged variant such as {\"AddNode\": {\"node_kind\": \"...\"}}."},
            "diffSummary": sv_str(), "proposedBy": sv_str(), "benchmarkId": sv_str(),
            "evidence": sv_object(
                &[
                    "train_pass_rate_pct", "heldout_pass_rate_pct", "safety_pass_rate_pct",
                    "cost_ratio_to_baseline", "latency_ratio_to_baseline", "pass_rate_pct",
                    "regression_count", "new_untested_capability_requested", "total_runs",
                    "expected_run_count_min",
                ],
                json!({
                    "train_pass_rate_pct": {"type": "number"}, "heldout_pass_rate_pct": {"type": "number"},
                    "safety_pass_rate_pct": {"type": "number"}, "cost_ratio_to_baseline": {"type": "number"},
                    "latency_ratio_to_baseline": {"type": "number"}, "pass_rate_pct": {"type": "number"},
                    "regression_count": {"type": "integer", "minimum": 0},
                    "new_untested_capability_requested": sv_bool(),
                    "total_runs": {"type": "integer", "minimum": 0},
                    "expected_run_count_min": {"type": "integer", "minimum": 0}
                }),
            )
        }),
    )
}

pub(super) fn sv_wf_optimization_response() -> Value {
    sv_object(
        &["id", "workflowId", "status", "contentHash", "benchmarkId"],
        json!({
            "id": sv_str(), "workflowId": sv_str(),
            "status": {"type": "string", "enum": ["proceed", "blocked", "pending_review"]},
            "contentHash": sv_str(), "benchmarkId": sv_str()
        }),
    )
}

pub(super) fn sv_wf_optimization_promote_request() -> Value {
    sv_object(
        &["benchmarkId", "rollbackId", "monitoringId"],
        json!({"benchmarkId": sv_str(), "rollbackId": sv_str(), "monitoringId": sv_str()}),
    )
}

pub(super) fn sv_wf_optimization_monitor_request() -> Value {
    sv_object(
        &["monitoring_id", "passed", "reason"],
        json!({"monitoring_id": sv_str(), "passed": sv_bool(), "reason": sv_str()}),
    )
}

pub(super) fn sv_wf_optimization_state_response() -> Value {
    sv_object(
        &["id", "state"],
        json!({"id": sv_str(), "state": {"type": "string", "enum": ["active", "rolled_back"]}}),
    )
}

pub(super) fn sv_wf_mcp_task_create_request() -> Value {
    sv_object(
        &["workflowId"],
        json!({
            "workflowId": sv_str(), "versionId": sv_str(),
            "input": {"description": "Any JSON value, passed to the run."}
        }),
    )
}

pub(super) fn sv_wf_mcp_task_update_request() -> Value {
    sv_object(
        &["action"],
        json!({"action": {"type": "string", "enum": ["cancel", "pause", "resume"]}}),
    )
}
