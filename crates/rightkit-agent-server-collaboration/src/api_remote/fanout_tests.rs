#[cfg(test)]
use super::*;

#[cfg(test)]
mod fanout_idempotency_tests {
    use super::*;
    use tower::ServiceExt as _;

    fn setup_channel_and_binding(
        storage: &rightkit_agent_engine_storage::Storage,
        session_id: &str,
    ) {
        storage
            .upsert_remote_channel(&rightkit_agent_engine_storage::RemoteChannelRow {
                id: "telegram".to_string(),
                kind: "telegram".to_string(),
                profile_id: "telegram".to_string(),
                enabled: true,
                configured: true,
                toolset: "default".to_string(),
                delivery_policy: "immediate".to_string(),
                trust: "untrusted".to_string(),
                state: "active".to_string(),
                last_success_at: None,
                last_error_at: None,
                last_error: None,
                updated_at: "2026-12-29T00:00:00Z".to_string(),
            })
            .expect("upsert channel");
        storage
            .upsert_remote_binding(&rightkit_agent_engine_storage::RemoteBindingRow {
                id: "bind-tg-1".to_string(),
                channel_id: "telegram".to_string(),
                target_key: opaque_remote_target_key("telegram", "chat-123"),
                session_id: Some(session_id.to_string()),
                target_label: Some("chat-123".to_string()),
                target_redacted: Some("telegram:chat-123".to_string()),
                status: "active".to_string(),
                created_at: "2026-12-29T00:00:00Z".to_string(),
                updated_at: "2026-12-29T00:00:00Z".to_string(),
            })
            .expect("upsert binding");
    }

    async fn post_fanout(state: crate::api::DaemonState, payload: Value) -> (StatusCode, Value) {
        let router = remote_routes().with_state(crate::ctx_of(&state));
        let request = axum::http::Request::post("/remote/channels/telegram/fanout")
            .header("content-type", "application/json")
            .body(axum::body::Body::from(payload.to_string()))
            .expect("request");
        let response = router.oneshot(request).await.expect("response");
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .expect("body bytes");
        let json: Value = serde_json::from_slice(&bytes).expect("json response");
        (status, json)
    }

    fn user_turn_count(state: &crate::api::DaemonState, session_id: &str) -> usize {
        let live = state.get_session(session_id).expect("session live");
        let transcript = live.transcript.lock().expect("transcript lock");
        transcript
            .iter()
            .filter(|msg| {
                matches!(
                    msg,
                    rightkit_agent_engine_protocol::TranscriptMessage::User { .. }
                )
            })
            .count()
    }

    #[tokio::test]
    async fn duplicate_idempotency_key_returns_prior_seq_without_submitting_second_turn() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("fanout-idempotency.sqlite");
        let session_id = "sess-tg-dedupe";

        let first_seq: i64;
        {
            let storage = rightkit_agent_engine_storage::Storage::open(&db).expect("open db");
            setup_channel_and_binding(&storage, session_id);
            let state = crate::scratch_state::scratch_daemon()
                .with_storage(crate::api::SharedStorage::new(storage));
            state.create_session(session_id, None, "", "Telegram Chat", None);

            let (status1, body1) = post_fanout(
                state.clone(),
                json!({
                    "text": "deploy status?",
                    "targetKey": "chat-123",
                    "sessionId": session_id,
                    "idempotencyKey": "telegram:bot42:update-1001"
                }),
            )
            .await;
            assert_eq!(status1, StatusCode::OK);
            assert_eq!(body1["ok"], true);
            assert_eq!(body1["delivered"], 1);
            first_seq = body1["results"][0]["seq"]
                .as_i64()
                .expect("first delivery has seq");
            assert_eq!(user_turn_count(&state, session_id), 1);

            // Duplicate delivery with the same idempotencyKey returns the exact prior seq
            // and does NOT submit a second turn.
            let (status2, body2) = post_fanout(
                state.clone(),
                json!({
                    "text": "deploy status?",
                    "targetKey": "chat-123",
                    "sessionId": session_id,
                    "idempotencyKey": "telegram:bot42:update-1001"
                }),
            )
            .await;
            assert_eq!(status2, StatusCode::OK);
            assert_eq!(body2["ok"], true);
            assert_eq!(body2["delivered"], 1);
            assert_eq!(body2["results"][0]["seq"].as_i64(), Some(first_seq));
            assert_eq!(user_turn_count(&state, session_id), 1);
        }

        // Simulate restart with a fresh DaemonState over the same SQLite database:
        // replaying the same update_id must still deduplicate and return `first_seq`.
        {
            let storage = rightkit_agent_engine_storage::Storage::open(&db).expect("reopen db");
            let state = crate::scratch_state::scratch_daemon()
                .with_storage(crate::api::SharedStorage::new(storage));
            state.create_session(session_id, None, "", "Telegram Chat", None);

            let (status3, body3) = post_fanout(
                state.clone(),
                json!({
                    "text": "deploy status?",
                    "targetKey": "chat-123",
                    "sessionId": session_id,
                    "idempotencyKey": "telegram:bot42:update-1001"
                }),
            )
            .await;
            assert_eq!(status3, StatusCode::OK);
            assert_eq!(body3["ok"], true);
            assert_eq!(body3["results"][0]["seq"].as_i64(), Some(first_seq));
            assert_eq!(
                user_turn_count(&state, session_id),
                0,
                "replayed key after restart must not submit a new turn"
            );
        }
    }

    #[tokio::test]
    async fn distinct_idempotency_keys_with_identical_text_submit_two_turns() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("fanout-distinct.sqlite");
        let session_id = "sess-tg-distinct";

        let storage = rightkit_agent_engine_storage::Storage::open(&db).expect("open db");
        setup_channel_and_binding(&storage, session_id);
        let state = crate::scratch_state::scratch_daemon()
            .with_storage(crate::api::SharedStorage::new(storage));
        state.create_session(session_id, None, "", "Telegram Chat", None);

        let (status1, body1) = post_fanout(
            state.clone(),
            json!({
                "text": "ping",
                "targetKey": "chat-123",
                "sessionId": session_id,
                "idempotencyKey": "telegram:bot42:update-2001"
            }),
        )
        .await;
        let (status2, body2) = post_fanout(
            state.clone(),
            json!({
                "text": "ping",
                "targetKey": "chat-123",
                "sessionId": session_id,
                "idempotencyKey": "telegram:bot42:update-2002"
            }),
        )
        .await;
        assert_eq!(status1, StatusCode::OK);
        assert_eq!(status2, StatusCode::OK);
        let seq1 = body1["results"][0]["seq"].as_i64().expect("seq1");
        let seq2 = body2["results"][0]["seq"].as_i64().expect("seq2");
        assert_ne!(seq1, seq2);
        assert_eq!(user_turn_count(&state, session_id), 2);
    }
}
