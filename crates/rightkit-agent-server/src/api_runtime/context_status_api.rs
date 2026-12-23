/// Fixed, authenticated read projection of `membrane status --json` (Pulse's Membrane CLI).
/// This exposes one typed operation rather than forwarding arbitrary commands.
async fn get_context_status(State(state): State<DaemonState>) -> Json<serde_json::Value> {
    let degraded_reason = state.context_degraded_reason().map(str::to_string);
    let backend = state.membrane.clone();
    let Json(mut status) = match tokio::task::spawn_blocking(move || backend.status()).await {
        Ok(Ok(info)) if info.mode == "off" => Json(serde_json::json!({
            "schemaVersion": crate::host_identity::schema("context-status.v1"),
            "state": "unavailable",
            "reason": degraded_reason.as_deref().unwrap_or(rightkit_memory_client::membrane::OFF_REASON),
            "contextDegraded": degraded_reason.is_some(),
            "degradedReason": degraded_reason,
        })),
        Ok(Ok(info)) => Json(serde_json::json!({
            "schemaVersion": crate::host_identity::schema("context-status.v1"),
            "state": info.mode,
            "source": "membrane_cli_status",
            "contextDegraded": degraded_reason.is_some(),
            "degradedReason": degraded_reason,
            "snapshot": info.raw
        })),
        Ok(Err(error)) => Json(serde_json::json!({
            "schemaVersion": crate::host_identity::schema("context-status.v1"),
            "state": "unavailable",
            "reason": error.to_string(),
            "contextDegraded": degraded_reason.is_some(),
            "degradedReason": degraded_reason,
        })),
        Err(_) => Json(serde_json::json!({
            "schemaVersion": crate::host_identity::schema("context-status.v1"),
            "state": "unavailable",
            "reason": "context_status_worker_failed",
            "contextDegraded": degraded_reason.is_some(),
            "degradedReason": degraded_reason,
        })),
    };
    // R21: the typed outcome of the binding decision. R26 (rightkit#2104): who hosts Membrane's
    // resident (`pulse`, this host's id, `other`, `none`) and whether this host may host it.
    let (decision, host) = tokio::task::spawn_blocking(|| {
        (
            crate::membrane_binding::current_decision(),
            crate::membrane_binding::resident_host::report(),
        )
    })
    .await
    .map(|(decision, host)| (Some(decision), Some(host)))
    .unwrap_or((None, None));
    if let Some(object) = status.as_object_mut() {
        object.insert(
            "outcome".into(),
            serde_json::to_value(decision.and_then(|decision| decision.off_reason))
                .unwrap_or(serde_json::Value::Null),
        );
        object.insert(
            "host".into(),
            serde_json::json!(host.as_ref().map_or("none", |report| report.host.as_str())),
        );
        object.insert(
            "residentHostOption".into(),
            serde_json::json!(host
                .as_ref()
                .is_some_and(|report| report.resident_host_option)),
        );
    }
    Json(status)
}

#[cfg(test)]
mod context_status_tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    #[tokio::test]
    async fn context_status_requires_daemon_token() {
        crate::scratch_state::use_scratch_state();
        let app = crate::api::build_router(DaemonState::new("context-token"));
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/runtime/context/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn context_status_is_typed_unavailable_without_pulse() {
        crate::scratch_state::use_scratch_state();
        let Json(body) = get_context_status(State(DaemonState::new(""))).await;
        assert_eq!(body["state"], "unavailable");
        assert_eq!(body["reason"], rightkit_memory_client::membrane::OFF_REASON);
    }
}
