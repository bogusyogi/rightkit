use super::*;

pub(super) async fn post_remote_channel_outbound_handler(
    State(state): State<CollaborationCtx>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<RemoteChannelOutboundRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    if let Err(status) = enforce_trusted_source_authority(&headers) {
        return (
            status,
            Json(
                json!({"ok": false, "error": "lower-trust source cannot send remote outbound deliveries"}),
            ),
        );
    }
    let text = body.text.trim();
    if text.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok": false, "error": "text is required"})),
        );
    }
    if body.targets.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok": false, "error": "at least one target is required"})),
        );
    }
    let Some(storage) = &state.storage else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"ok": false, "error": "storage not available"})),
        );
    };
    let stored_channels = stored_remote_channels(&state).await;
    let stored_channel = stored_channels.iter().find(|row| row.id == id);
    let Some(mut descriptor) = base_remote_channel_descriptor(&state, &id, None) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"ok": false, "error": "remote channel not found"})),
        );
    };
    if let Some(row) = stored_channel {
        apply_stored_channel_profile(&mut descriptor, row);
    }
    if !descriptor.enabled {
        return (
            StatusCode::CONFLICT,
            Json(json!({"ok": false, "error": "remote channel is disabled"})),
        );
    }
    if descriptor.kind != "webhook" {
        return (
            StatusCode::CONFLICT,
            Json(
                json!({"ok": false, "error": "remote channel does not support outbound delivery"}),
            ),
        );
    }

    let source = body
        .source
        .as_deref()
        .map(clean_remote_source_label)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "remote-channel-outbound".to_string());
    let delivery_kind = body
        .delivery_kind
        .as_deref()
        .map(clean_remote_source_label)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| format!("outbound-{id}"));
    let session_id = body
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(String::from);
    let adapter = rightkit_bot_messaging::WebhookChannelAdapter::new();
    let mut results = Vec::new();
    let mut delivered = 0usize;
    let mut failed = 0usize;
    for target in body.targets {
        let payload = rightkit_bot_messaging::RemoteDeliveryPayload {
            kind: "remoteChannelOutbound".to_string(),
            source: source.clone(),
            delivery_kind: delivery_kind.clone(),
            schedule_id: None,
            session_id: session_id.clone(),
            status: None,
            content: text.to_string(),
            artifact_path: None,
        };
        let delivery_target = rightkit_bot_messaging::RemoteDeliveryTarget {
            channel: id.clone(),
            target: target.target,
            allow_private_network: target.allow_private_network,
        };
        let record = match adapter
            .deliver(delivery_target.clone(), payload.clone())
            .await
        {
            Ok(record) => {
                delivered += 1;
                record
            }
            Err(error) => {
                failed += 1;
                adapter
                    .record_delivery(delivery_target, payload, "failed", Some(error.to_string()))
                    .unwrap_or_else(|_| rightkit_bot_messaging::RemoteDeliveryRecord {
                        id: format!("remote-delivery-{}", status_timestamp()),
                        channel: id.clone(),
                        target_redacted: "<invalid-url>".to_string(),
                        status: "failed".to_string(),
                        error: Some(error.to_string()),
                        payload: rightkit_bot_messaging::RemoteDeliveryPayload {
                            kind: "remoteChannelOutbound".to_string(),
                            source: source.clone(),
                            delivery_kind: delivery_kind.clone(),
                            schedule_id: None,
                            session_id: session_id.clone(),
                            status: None,
                            content: text.to_string(),
                            artifact_path: None,
                        },
                        created_at: status_timestamp(),
                    })
            }
        };
        record_remote_outbound_delivery(storage, &record).await;
        results.push(json!({
            "id": record.id,
            "targetRedacted": record.target_redacted,
            "status": record.status,
            "deliveryKind": record.payload.delivery_kind,
            "error": record.error,
            "createdAt": record.created_at,
        }));
    }

    (
        StatusCode::OK,
        Json(json!({
            "ok": failed == 0,
            "channelId": id,
            "attempted": delivered + failed,
            "delivered": delivered,
            "failed": failed,
            "results": results,
        })),
    )
}

pub(super) async fn post_remote_channel_fanout_handler(
    State(state): State<CollaborationCtx>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<RemoteChannelFanoutRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    if let Err(status) = enforce_trusted_source_authority(&headers) {
        return (
            status,
            Json(
                json!({"ok": false, "error": "lower-trust source cannot send remote outbound deliveries"}),
            ),
        );
    }
    let text = body.text.trim();
    if text.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok": false, "error": "text is required"})),
        );
    }
    let idempotency_key =
        match resolve_fanout_idempotency_key(body.idempotency_key.as_deref(), &headers) {
            Ok(key) => key,
            Err(message) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"ok": false, "error": message})),
                )
            }
        };
    let Some(storage) = &state.storage else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"ok": false, "error": "storage not available"})),
        );
    };
    let stored_channels = stored_remote_channels(&state).await;
    let stored_channel = stored_channels.iter().find(|row| row.id == id);
    let Some(mut descriptor) = base_remote_channel_descriptor(&state, &id, None) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"ok": false, "error": "remote channel not found"})),
        );
    };
    if let Some(row) = stored_channel {
        apply_stored_channel_profile(&mut descriptor, row);
    }
    if !descriptor.enabled {
        return (
            StatusCode::CONFLICT,
            Json(json!({"ok": false, "error": "remote channel is disabled"})),
        );
    }

    let bindings = {
        let store = storage.lock().await;
        match store.list_remote_bindings_for_channel(&id) {
            Ok(rows) => rows,
            Err(e) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"ok": false, "error": e.to_string()})),
                )
            }
        }
    };
    let requested_target_key = body
        .target_key
        .as_deref()
        .map(|target| opaque_remote_target_key(&id, target));
    let requested_session_id = body
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let active_bindings = bindings
        .into_iter()
        .filter(|row| {
            row.status == "active"
                && row.session_id.is_some()
                && requested_target_key
                    .as_deref()
                    .map(|target| row.target_key == target)
                    .unwrap_or(true)
                && requested_session_id
                    .map(|session_id| row.session_id.as_deref() == Some(session_id))
                    .unwrap_or(true)
        })
        .collect::<Vec<_>>();

    let mut results = Vec::new();
    let mut delivered = 0usize;
    let mut failed = 0usize;
    for binding in &active_bindings {
        let session_id = binding.session_id.as_deref().unwrap_or_default();
        let target_redacted = binding
            .target_redacted
            .clone()
            .or_else(|| binding.target_label.clone())
            .unwrap_or_else(|| redacted_remote_target(&id, &binding.target_key));
        let source = body.source.as_deref().map(clean_remote_source_label);

        let idempotency_claim = if let Some(key) = idempotency_key.as_deref() {
            let scoped_key = format!("{id}:{}:{key}", binding.id);
            let digest =
                fanout_request_digest(&id, &binding.id, session_id, text, source.as_deref());
            let correlation_id = rightkit_agent_engine_protocol::uuid_v7();
            let now = crate::api::now_iso();
            let decision = {
                let store = storage.lock().await;
                store.claim_idempotent_request_wire(
                    session_id,
                    "remote_fanout",
                    &scoped_key,
                    &digest,
                    &correlation_id,
                    &now,
                )
            };
            match decision {
                Ok(ref value) if value["decision"].as_str() == Some("fresh") => {
                    Some((scoped_key, digest))
                }
                Ok(ref value) if value["decision"].as_str() == Some("replay") => {
                    if let Some(replayed) = value["responseJson"]
                        .as_str()
                        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                    {
                        delivered += 1;
                        results.push(replayed);
                        continue;
                    }
                    failed += 1;
                    results.push(json!({
                        "bindingId": binding.id,
                        "sessionId": session_id,
                        "targetRedacted": target_redacted,
                        "status": "failed",
                        "seq": null,
                        "error": "stored fanout idempotency receipt could not be decoded",
                    }));
                    continue;
                }
                Ok(ref value)
                    if value["decision"].as_str() == Some("pending")
                        && value["admissionSeq"].as_i64().is_some_and(|seq| seq > 0) =>
                {
                    let seq = value["admissionSeq"].as_i64().unwrap_or_default();
                    let result = json!({
                        "bindingId": binding.id,
                        "sessionId": session_id,
                        "targetRedacted": target_redacted,
                        "status": "delivered",
                        "seq": seq,
                        "error": null,
                    });
                    let _ = storage.lock().await.complete_idempotent_request(
                        session_id,
                        "remote_fanout",
                        &scoped_key,
                        &digest,
                        &result.to_string(),
                        &crate::api::now_iso(),
                    );
                    delivered += 1;
                    results.push(result);
                    continue;
                }
                Ok(ref value) if value["decision"].as_str() == Some("pending") => {
                    failed += 1;
                    results.push(json!({
                        "bindingId": binding.id,
                        "sessionId": session_id,
                        "targetRedacted": target_redacted,
                        "status": "failed",
                        "seq": null,
                        "error": "duplicate idempotency key is already in progress or has unknown outcome",
                    }));
                    continue;
                }
                Ok(ref value) if value["decision"].as_str() == Some("conflict") => {
                    failed += 1;
                    results.push(json!({
                        "bindingId": binding.id,
                        "sessionId": session_id,
                        "targetRedacted": target_redacted,
                        "status": "failed",
                        "seq": null,
                        "error": "idempotency key was already used with a different payload",
                    }));
                    continue;
                }
                Ok(_) => {
                    failed += 1;
                    results.push(json!({
                        "bindingId": binding.id,
                        "sessionId": session_id,
                        "targetRedacted": target_redacted,
                        "status": "failed",
                        "seq": null,
                        "error": "unexpected idempotency claim decision",
                    }));
                    continue;
                }
                Err(error) => {
                    failed += 1;
                    results.push(json!({
                        "bindingId": binding.id,
                        "sessionId": session_id,
                        "targetRedacted": target_redacted,
                        "status": "failed",
                        "seq": null,
                        "error": format!("idempotency claim failed: {error}"),
                    }));
                    continue;
                }
            }
        } else {
            None
        };

        let submit = state
            .control
            .submit_remote_channel_text_with_nonce(
                session_id,
                &id,
                text,
                (source.as_deref(), Some(&target_redacted)),
                idempotency_claim
                    .as_ref()
                    .map(|(scoped_key, _)| scoped_key.clone()),
            )
            .await;
        let (status, seq, error) = match submit {
            Ok(seq) => {
                delivered += 1;
                ("delivered".to_string(), Some(seq), None)
            }
            Err(e) => {
                failed += 1;
                ("failed".to_string(), None, Some(e))
            }
        };
        let result = json!({
            "bindingId": binding.id,
            "sessionId": session_id,
            "targetRedacted": target_redacted,
            "status": status,
            "seq": seq,
            "error": error,
        });
        if let Some((scoped_key, digest)) = idempotency_claim {
            let store = storage.lock().await;
            if seq.is_some() {
                let _ = store.complete_idempotent_request(
                    session_id,
                    "remote_fanout",
                    &scoped_key,
                    &digest,
                    &result.to_string(),
                    &crate::api::now_iso(),
                );
            } else if error
                .as_deref()
                .is_some_and(|msg| msg.contains("not found"))
            {
                let _ = store.release_idempotent_request(
                    session_id,
                    "remote_fanout",
                    &scoped_key,
                    &digest,
                );
            } else {
                let _ = store.mark_idempotent_request_unknown(
                    session_id,
                    "remote_fanout",
                    &scoped_key,
                    &digest,
                    &crate::api::now_iso(),
                );
            }
        }
        record_remote_fanout_delivery(
            storage,
            &id,
            binding,
            &target_redacted,
            text,
            &status,
            error.as_deref(),
        )
        .await;
        results.push(result);
    }

    (
        StatusCode::OK,
        Json(json!({
            "ok": failed == 0,
            "channelId": id,
            "attempted": active_bindings.len(),
            "delivered": delivered,
            "failed": failed,
            "results": results,
        })),
    )
}

pub(super) async fn record_remote_outbound_delivery(
    storage: &crate::api::SharedStorage,
    record: &rightkit_bot_messaging::RemoteDeliveryRecord,
) {
    let row = rightkit_agent_engine_storage::RemoteDeliveryRow {
        id: record.id.clone(),
        channel_id: record.channel.clone(),
        binding_id: None,
        target_redacted: record.target_redacted.clone(),
        status: record.status.clone(),
        delivery_kind: record.payload.delivery_kind.clone(),
        payload_json: serde_json::to_string(&record.payload).unwrap_or_else(|_| "{}".to_string()),
        error: record.error.clone(),
        created_at: record.created_at.clone(),
    };
    let store = storage.lock().await;
    if let Err(e) = store.record_remote_delivery(&row) {
        eprintln!(
            "[remote] failed to record outbound delivery {}: {e}",
            row.id
        );
    }
}

pub(super) async fn record_remote_fanout_delivery(
    storage: &crate::api::SharedStorage,
    channel_id: &str,
    binding: &rightkit_agent_engine_storage::RemoteBindingRow,
    target_redacted: &str,
    text: &str,
    status: &str,
    error: Option<&str>,
) {
    let payload = rightkit_bot_messaging::RemoteDeliveryPayload {
        kind: "remoteChannelFanout".to_string(),
        source: "remote-channel".to_string(),
        delivery_kind: "inbound_session_message".to_string(),
        schedule_id: None,
        session_id: binding.session_id.clone(),
        status: Some(status.to_string()),
        content: text.to_string(),
        artifact_path: None,
    };
    // Ids must be unique: the store replaces on id, and status_timestamp() has 1s resolution.
    static FANOUT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let row = rightkit_agent_engine_storage::RemoteDeliveryRow {
        id: format!(
            "remote-fanout-{}-{}-{}-{}",
            channel_id,
            binding.id,
            nanos,
            FANOUT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ),
        channel_id: channel_id.to_string(),
        binding_id: Some(binding.id.clone()),
        target_redacted: target_redacted.to_string(),
        status: status.to_string(),
        delivery_kind: "inbound_session_message".to_string(),
        payload_json: serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string()),
        error: error.map(str::to_string),
        created_at: status_timestamp(),
    };
    let store = storage.lock().await;
    if let Err(e) = store.record_remote_delivery(&row) {
        eprintln!("[remote] failed to record fanout delivery {}: {e}", row.id);
    }
}

pub(super) const MAX_FANOUT_IDEMPOTENCY_KEY_BYTES: usize = 256;

pub(super) fn resolve_fanout_idempotency_key(
    body_key: Option<&str>,
    headers: &HeaderMap,
) -> Result<Option<String>, &'static str> {
    let raw = match body_key.map(str::trim).filter(|k| !k.is_empty()) {
        Some(key) => Some(key),
        None => match headers.get("idempotency-key") {
            Some(value) => {
                let s = value
                    .to_str()
                    .map_err(|_| "idempotency-key header must be valid UTF-8")?
                    .trim();
                (!s.is_empty()).then_some(s)
            }
            None => None,
        },
    };
    match raw {
        Some(key) if key.len() > MAX_FANOUT_IDEMPOTENCY_KEY_BYTES => {
            Err("idempotencyKey must be at most 256 bytes")
        }
        Some(key) => Ok(Some(key.to_string())),
        None => Ok(None),
    }
}

pub(super) fn fanout_request_digest(
    channel_id: &str,
    binding_id: &str,
    session_id: &str,
    text: &str,
    source: Option<&str>,
) -> String {
    let mut hasher = rightkit_fs::digest::Sha256Hasher::new();
    for part in [
        "remote_fanout",
        channel_id,
        binding_id,
        session_id,
        text,
        source.unwrap_or(""),
    ] {
        hasher.update(part.as_bytes());
        hasher.update(&[0]);
    }
    hasher.finalize()
}
