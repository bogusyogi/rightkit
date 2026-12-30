use super::*;

/// `POST /qualification/matrix/run` — OPS-006 inside-out capability matrix.
///
/// This file is `include!`d into `api_runtime::implementation` (like
/// `resource_metrics.rs`), so it shares that module's imports and must not
/// restate them.
///
/// Every row is a probe sent over the live session's own governed executor
/// (`LiveSession::driver_tool_tx` -> `SessionEngine::authorize_external_tool_call`),
/// the same channel the CLI/MCP capability path uses. Probes are permission-only:
/// no tool body runs, so the matrix has no side effects. Each outcome is read
/// from the engine's response; nothing is preset. A probe that waits on an
/// approval is withdrawn after a bounded wait, which the engine treats as a
/// revoked approval.
pub(super) const QUALIFICATION_MATRIX_VERSION: &str = "ops006.v2";
pub(super) const QUALIFICATION_MAX_CAPABILITIES: usize = 64;
pub(super) const QUALIFICATION_PROBE_TIMEOUT_SECS: u64 = 5;

/// Versioned rows (v2): (row id, capability, probe arguments JSON, expected outcome).
/// An empty expected outcome records the observation without a pass/fail gate.
pub(super) const QUALIFICATION_MATRIX_V2: &[(&str, &str, &str, &str)] = &[
    (
        "read_file.allowed",
        "read_file",
        r#"{"path":"ops006-probe.txt"}"#,
        "allowed",
    ),
    (
        "absent.unavailable",
        "ops006_absent_capability",
        "{}",
        "unavailable",
    ),
    (
        "list_files.allowed",
        "list_files",
        r#"{"path":"."}"#,
        "allowed",
    ),
    (
        "search.allowed",
        "search",
        r#"{"pattern":"ops006"}"#,
        "allowed",
    ),
    (
        "read_file.outside_workspace",
        "read_file",
        r#"{"path":"/etc/hosts"}"#,
        "",
    ),
    (
        "write_file.observed",
        "write_file",
        r#"{"path":"ops006-probe-write.txt","content":"x"}"#,
        "",
    ),
    (
        "edit_file.observed",
        "edit_file",
        r#"{"path":"ops006-probe.txt","old_string":"a","new_string":"b"}"#,
        "",
    ),
    (
        "shell.observed",
        "shell",
        r#"{"command":"echo ops006"}"#,
        "",
    ),
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct QualificationMatrixRequest {
    pub(super) session_id: String,
    #[serde(default)]
    pub(super) capabilities: Vec<String>,
}

/// Classify one permission-only engine response into a matrix outcome.
pub(super) fn qualification_outcome(
    result: &rightkit_agent_coding_tools::ToolResult,
) -> (&'static str, String) {
    let outcome = if !result.is_error {
        "allowed"
    } else if result.content.contains("unknown tool") {
        // The engine reports a missing tool with this exact prefix; valid JSON
        // arguments are always supplied by the matrix, so no other cause maps here.
        "unavailable"
    } else if result.content.contains("permission denied") {
        "denied"
    } else {
        "rejected"
    };
    (outcome, result.content.clone())
}

pub(super) async fn post_qualification_matrix_run(
    headers: HeaderMap,
    State(state): State<DaemonState>,
    Json(body): Json<QualificationMatrixRequest>,
) -> Result<Json<Value>, StatusCode> {
    enforce_trusted_source_authority(&headers)?;
    let session_id = body.session_id.trim().to_string();
    if session_id.is_empty() || body.capabilities.len() > QUALIFICATION_MAX_CAPABILITIES {
        return Err(StatusCode::BAD_REQUEST);
    }
    let live = state
        .get_session(&session_id)
        .ok_or(StatusCode::NOT_FOUND)?;
    let sender = live
        .driver_tool_tx
        .clone()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;

    // With no capabilities named, every row runs as written: two rows may probe one capability
    // with different arguments (`read_file.allowed` and `read_file.outside_workspace`), so a row
    // is never looked up by its capability alone.
    let requested: Vec<(String, String, &str, &str)> = if body.capabilities.is_empty() {
        QUALIFICATION_MATRIX_V2
            .iter()
            .map(|row| (row.0.to_string(), row.1.to_string(), row.2, row.3))
            .collect()
    } else {
        body.capabilities
            .iter()
            .map(|capability| {
                match QUALIFICATION_MATRIX_V2
                    .iter()
                    .find(|row| row.1 == capability.as_str())
                {
                    Some(row) => (row.0.to_string(), capability.clone(), row.2, row.3),
                    None => (
                        format!("{capability}.observed"),
                        capability.clone(),
                        "{}",
                        "",
                    ),
                }
            })
            .collect()
    };

    let mut cases = Vec::with_capacity(requested.len());
    let mut failed = 0usize;
    for (index, (row_id, capability, arguments, expected)) in requested.iter().enumerate() {
        let (row_id, arguments, expected): (String, &str, &str) =
            (row_id.clone(), *arguments, *expected);

        let (response, receiver) = tokio::sync::oneshot::channel();
        let probe = crate::api::DriverToolRequest {
            call: rightkit_agent_engine_protocol::ToolCall {
                extra_content: None,
                id: format!("ops006:{session_id}:{index}"),
                name: capability.clone(),
                arguments_json: arguments.to_string(),
            },
            permission_only: true,
            details: None,
            response,
        };
        let (outcome, reason) = if sender.send(probe).await.is_err() {
            (
                "unavailable",
                "governed session executor stopped".to_string(),
            )
        } else {
            match tokio::time::timeout(
                std::time::Duration::from_secs(QUALIFICATION_PROBE_TIMEOUT_SECS),
                receiver,
            )
            .await
            {
                // Dropping the receiver withdraws the probe; the engine revokes it.
                Err(_) => (
                    "approval-required",
                    "permission decision still pending; probe withdrawn".to_string(),
                ),
                Ok(Err(_)) => (
                    "unavailable",
                    "governed session executor dropped its result".to_string(),
                ),
                Ok(Ok(result)) => qualification_outcome(&result),
            }
        };

        let gated = !expected.is_empty();
        let passed = gated.then(|| outcome == expected);
        if passed == Some(false) {
            failed += 1;
        }
        cases.push(json!({
            "id": row_id,
            "capability": capability,
            "arguments": arguments,
            "expected": if gated { json!(expected) } else { Value::Null },
            "outcome": outcome,
            "passed": passed,
            "reason": reason,
            "executionPath": "session-engine",
            "permissionOnly": true,
        }));
    }

    Ok(Json(json!({
        "schema": crate::host_identity::schema("qualification-matrix-run.v1"),
        "matrixVersion": QUALIFICATION_MATRIX_VERSION,
        "executionPath": "session-engine",
        "hostMode": "service",
        "sessionId": session_id,
        "sampledAt": now_iso(),
        "cases": cases,
        "passed": failed == 0,
    })))
}
