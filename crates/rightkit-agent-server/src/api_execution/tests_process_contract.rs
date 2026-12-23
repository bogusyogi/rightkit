#[cfg(test)]
mod tests_process_contract {
    use super::tests_support::*;
    use super::*;
    use axum::body::Body;
    use axum::http::Request;

    use http_body_util::BodyExt;
    use tower::ServiceExt;

    async fn call(
        app: &axum::Router,
        method: &str,
        uri: &str,
        body: Option<serde_json::Value>,
    ) -> (StatusCode, serde_json::Value) {
        let builder = Request::builder().method(method).uri(uri);
        let request = match body {
            Some(body) => builder
                .header("content-type", "application/json")
                .body(Body::from(body.to_string())),
            None => builder.body(Body::empty()),
        }
        .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        )
    }

    fn app_with_session(label: &str, id: &str) -> axum::Router {
        crate::scratch_state::use_scratch_state();
        let root = test_workspace(label);
        let state = DaemonState::new("");
        state.create_session(id, None, &root.to_string_lossy(), "Terminal", None);
        crate::api::build_router(state)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_create_names_the_bad_field_and_spawns_nothing() {
        let app = app_with_session("contract-refused", "tp-refused");
        let create = "/execution/processes";
        for (body, status, error) in [
            (
                serde_json::json!({"sessionId": "  "}),
                StatusCode::BAD_REQUEST,
                "sessionId is required",
            ),
            (
                serde_json::json!({"sessionId": "no-such-session"}),
                StatusCode::NOT_FOUND,
                "session not found",
            ),
            (
                serde_json::json!({"sessionId": "tp-refused", "executionChannel": "tty"}),
                StatusCode::BAD_REQUEST,
                "unsupported executionChannel 'tty'",
            ),
            (
                serde_json::json!({"sessionId": "tp-refused", "persistence": "forever"}),
                StatusCode::BAD_REQUEST,
                "unsupported persistence 'forever'",
            ),
            (
                serde_json::json!({
                    "sessionId": "tp-refused",
                    "executionChannel": "pty",
                    "ptySize": {"rows": 0, "cols": 80, "pixelWidth": 0, "pixelHeight": 0}
                }),
                StatusCode::BAD_REQUEST,
                "ptySize rows/cols must be in 1..32767",
            ),
        ] {
            let (got, reply) = call(&app, "POST", create, Some(body)).await;
            assert_eq!(got, status, "{error}: {reply}");
            assert_eq!(reply["error"], error);
        }
        let (_, listed) = call(&app, "GET", create, None).await;
        assert!(!listed["processes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["sessionId"] == "tp-refused"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stdin_is_fenced_by_lease_and_sequence_across_detach_and_attach() {
        let app = app_with_session("contract-lease", "tp-lease");
        let (status, created) = call(
            &app,
            "POST",
            "/execution/processes",
            Some(serde_json::json!({"sessionId": "tp-lease", "persistence": "service"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{created}");
        let row = created["process"].clone();
        let id = row["id"].as_str().unwrap().to_string();
        let base = format!("/execution/processes/{id}");
        let stdin = format!("{base}/stdin");
        let first_epoch = row["leaseEpoch"].as_u64().unwrap();

        for (body, error) in [
            (
                serde_json::json!({"input": "echo nope"}),
                "leaseEpoch is required",
            ),
            (
                serde_json::json!({"input": "echo nope", "leaseEpoch": first_epoch}),
                "inputSequence is required",
            ),
            (
                serde_json::json!({
                    "input": "x", "inputBase64": "!!not base64!!",
                    "leaseEpoch": 1, "inputSequence": 1
                }),
                "invalid inputBase64",
            ),
        ] {
            let (status, reply) = call(&app, "POST", &stdin, Some(body)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{error}: {reply}");
            assert_eq!(reply["error"], error);
        }

        // An inline process cannot be detached; only a Service one keeps a lease.
        let (status, inline) = call(
            &app,
            "POST",
            "/execution/processes",
            Some(serde_json::json!({"sessionId": "tp-lease"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{inline}");
        let inline_id = inline["process"]["id"].as_str().unwrap().to_string();
        let (status, refused) = call(
            &app,
            "POST",
            &format!("/execution/processes/{inline_id}/detach"),
            None,
        )
        .await;
        let _ = call(
            &app,
            "POST",
            &format!("/execution/processes/{inline_id}/kill"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(
            refused["error"],
            "inline process cannot be detached; use Service persistence"
        );

        let (status, detached) = call(&app, "POST", &format!("{base}/detach"), None).await;
        assert_eq!(status, StatusCode::OK, "{detached}");
        assert_eq!(detached["processId"], id.as_str());
        assert_eq!(detached["attached"], false);
        let (status, attached) = call(&app, "POST", &format!("{base}/attach"), None).await;
        assert_eq!(status, StatusCode::OK, "{attached}");
        assert_eq!(attached["process"]["attachment"], "attached");
        let epoch = attached["leaseEpoch"].as_u64().unwrap();
        assert!(epoch > first_epoch, "{first_epoch} -> {epoch}");
        let sequence = attached["nextInputSequence"].as_u64().unwrap();

        let (status, stale) = call(
            &app,
            "POST",
            &stdin,
            Some(serde_json::json!({
                "input": "echo stale", "appendNewline": true,
                "leaseEpoch": first_epoch, "inputSequence": sequence
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{stale}");

        let (status, written) = call(
            &app,
            "POST",
            &stdin,
            Some(serde_json::json!({
                "input": "echo lease-ok", "appendNewline": true,
                "leaseEpoch": epoch, "inputSequence": sequence
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{written}");
        let (status, acked) = call(
            &app,
            "POST",
            &format!("{base}/ack"),
            Some(serde_json::json!({"leaseEpoch": epoch, "sequence": sequence})),
        )
        .await;
        let _ = call(&app, "POST", &format!("{base}/kill"), None).await;
        assert_eq!(status, StatusCode::OK, "{acked}");
        assert_eq!(acked["leaseEpoch"], epoch);
        assert!(acked["lastAckedInputSequence"].as_u64().unwrap() >= sequence);

        for action in ["attach", "detach"] {
            let (status, _) = call(
                &app,
                "POST",
                &format!("/execution/processes/proc-does-not-exist/{action}"),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{action}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn attach_refuses_to_guess_whether_unacknowledged_input_ran() {
        let app = app_with_session("tp-reconcile", "tp-reconcile");
        let (status, created) = call(
            &app,
            "POST",
            "/execution/processes",
            Some(serde_json::json!({"sessionId": "tp-reconcile", "persistence": "service"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{created}");
        let process = &created["process"];
        let base = format!("/execution/processes/{}", process["id"].as_str().unwrap());
        let (status, written) = call(
            &app,
            "POST",
            &format!("{base}/stdin"),
            Some(serde_json::json!({
                "input": "echo unacknowledged",
                "appendNewline": true,
                "leaseEpoch": process["leaseEpoch"],
                "inputSequence": process["nextInputSequence"],
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{written}");
        let (status, detached) = call(&app, "POST", &format!("{base}/detach"), None).await;
        assert_eq!(status, StatusCode::OK, "{detached}");
        let (status, refused) = call(&app, "POST", &format!("{base}/attach"), None).await;
        let (reconciled_status, reconciled) = call(
            &app,
            "POST",
            &format!("{base}/attach"),
            Some(serde_json::json!({"reconcileUnacknowledgedInput": "delivered"})),
        )
        .await;
        let _ = call(&app, "POST", &format!("{base}/kill"), None).await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(reconciled_status, StatusCode::OK, "{reconciled}");
    }
}
