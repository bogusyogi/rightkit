// HTTP contract of the session and permission routes, driven through the real router.

async fn contract_call(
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

fn contract_state(
    root: &std::path::Path,
) -> (
    DaemonState,
    std::sync::Arc<tokio::sync::Mutex<rightkit_agent_engine_storage::Storage>>,
) {
    crate::scratch_state::use_scratch_state();
    let storage = Arc::new(tokio::sync::Mutex::new(
        rightkit_agent_engine_storage::Storage::open_in_memory().unwrap(),
    ));
    let state = DaemonState::new("")
        .with_storage(storage.clone())
        .with_workspace_trust_store_path(root.join("workspace-trust.json"))
        .with_permission_rule_store_path(root.join("permission-rules.json"));
    (state, storage)
}

fn contract_row<'a>(rows: &'a serde_json::Value, id: &str) -> Option<&'a serde_json::Value> {
    rows.as_array()?.iter().find(|row| row["id"] == id)
}

fn assert_contract_error(body: &serde_json::Value, code: &str) {
    assert_eq!(
        body["schemaVersion"],
        crate::host_identity::schema("error.v1"),
        "{body}"
    );
    assert_eq!(body["code"], code, "{body}");
    assert_eq!(body["retryable"], false, "{body}");
    assert_eq!(body["effectState"], "none", "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn create_refuses_a_duplicate_id_and_a_misspelled_permission_mode() {
    let root = unique_temp_dir("contract-create");
    let (state, storage) = contract_state(&root);
    let app = build_router(state);
    let workspace = root.to_string_lossy().into_owned();

    let (status, body) = contract_call(
        &app,
        "POST",
        "/sessions",
        Some(serde_json::json!({"id": "crt1", "workspaceRoot": workspace})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    wait_for_session(&storage, "crt1").await;

    let (status, body) = contract_call(
        &app,
        "POST",
        "/sessions",
        Some(serde_json::json!({"id": "crt1", "workspaceRoot": workspace})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_contract_error(&body, "conflict");

    let (status, body) = contract_call(
        &app,
        "POST",
        "/sessions",
        Some(serde_json::json!({
            "id": "crt-bad-mode", "workspaceRoot": workspace, "permissionMode": "yolo-ish"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "not downgraded: {body}");
    assert_contract_error(&body, "invalid_request");
    let (_, rows) = contract_call(&app, "GET", "/sessions", None).await;
    assert!(contract_row(&rows, "crt-bad-mode").is_none(), "{rows}");
}

#[tokio::test(flavor = "multi_thread")]
async fn list_filters_and_patch_update_the_merged_session_rows() {
    let root = unique_temp_dir("contract-list");
    let (state, storage) = contract_state(&root);
    let workspace = root.to_string_lossy().into_owned();
    state.create_session("ls-old", None, &workspace, "Old", None);
    // Timestamps have one-second resolution.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    state.create_session("ls-new", None, &workspace, "New", None);
    wait_for_session(&storage, "ls-old").await;
    wait_for_session(&storage, "ls-new").await;
    let app = build_router(state);

    let (status, rows) = contract_call(&app, "GET", "/sessions", None).await;
    assert_eq!(status, StatusCode::OK);
    let ids: Vec<&str> = rows
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["id"].as_str())
        .collect();
    let old_at = ids.iter().position(|id| *id == "ls-old").unwrap();
    let new_at = ids.iter().position(|id| *id == "ls-new").unwrap();
    assert!(new_at < old_at, "most recently created first: {ids:?}");

    let (status, body) = contract_call(
        &app,
        "PATCH",
        "/sessions/ls-new",
        Some(serde_json::json!({"tags": ["keep", "bug"], "title": "Tagged"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["updated"], true);
    assert_eq!(body["id"], "ls-new");
    assert_eq!(body["modelUpdated"], false);
    assert_eq!(body["driverKindUpdated"], false);
    assert_eq!(body["inferenceSelectionUpdated"], false);
    let (_, tagged) = contract_call(&app, "GET", "/sessions?tag=bug", None).await;
    assert_eq!(tagged.as_array().unwrap().len(), 1, "{tagged}");
    assert_eq!(tagged[0]["id"], "ls-new");
    assert_eq!(tagged[0]["title"], "Tagged");
    let (_, none) = contract_call(&app, "GET", "/sessions?tag=absent", None).await;
    assert_eq!(none, serde_json::json!([]));

    let (_, running) = contract_call(&app, "GET", "/sessions?status=running", None).await;
    assert!(contract_row(&running, "ls-old").is_some());
    assert!(contract_row(&running, "ls-new").is_some());
    let (_, done) = contract_call(&app, "GET", "/sessions?status=done", None).await;
    assert_eq!(done, serde_json::json!([]));

    let (status, body) = contract_call(
        &app,
        "PATCH",
        "/sessions/ls-old",
        Some(serde_json::json!({"status": "archived"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, archived) = contract_call(&app, "GET", "/sessions?status=archived", None).await;
    assert!(contract_row(&archived, "ls-old").is_some(), "{archived}");

    let (status, body) = contract_call(
        &app,
        "PATCH",
        "/sessions/ls-new",
        Some(serde_json::json!({"status": "bogus"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_contract_error(&body, "invalid_request");
    let (status, body) = contract_call(
        &app,
        "PATCH",
        "/sessions/pt-missing",
        Some(serde_json::json!({"title": "x"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_contract_error(&body, "resource_not_found");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_receipt_replays_and_a_reused_key_with_another_body_conflicts() {
    let root = unique_temp_dir("contract-receipt");
    let (state, storage) = contract_state(&root);
    state.create_session("rc1", None, &root.to_string_lossy(), "Receipt", None);
    wait_for_session(&storage, "rc1").await;
    let app = build_router(state);
    let message = serde_json::json!({"text": "NONCE-TEXT-1", "nonce": "retry-key-1"});

    let (status, first) = contract_call(
        &app,
        "POST",
        "/sessions/rc1/messages",
        Some(message.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(
        first["schemaVersion"],
        crate::host_identity::schema("machine.v1")
    );
    assert_eq!(first["sessionId"], "rc1");
    assert_eq!(first["requestId"], "retry-key-1");
    assert_eq!(first["effectState"], "committed");
    assert_eq!(first["accepted"], true);

    let (status, replay) =
        contract_call(&app, "POST", "/sessions/rc1/messages", Some(message)).await;
    assert_eq!(status, StatusCode::OK, "{replay}");
    assert_eq!(replay, first, "a replay returns the original receipt");

    let (status, conflict) = contract_call(
        &app,
        "POST",
        "/sessions/rc1/messages",
        Some(serde_json::json!({"text": "DIFFERENT", "nonce": "retry-key-1"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
    assert_contract_error(&conflict, "idempotency_key_conflict");

    let (status, bad) = contract_call(
        &app,
        "POST",
        "/sessions/rc1/messages",
        Some(serde_json::json!({"text": "x", "nonce": "k".repeat(257)})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    assert_contract_error(&bad, "idempotency_key_invalid");
}

#[tokio::test(flavor = "multi_thread")]
async fn event_history_pages_both_ways_filters_by_kind_and_404s_unknown_sessions() {
    let root = unique_temp_dir("contract-history");
    let (state, storage) = contract_state(&root);
    state.create_session("hs1", None, &root.to_string_lossy(), "History", None);
    wait_for_session(&storage, "hs1").await;
    {
        let mut store = storage.lock().await;
        for index in 0..3 {
            let seq = store.latest_seq("hs1").unwrap() + 1;
            let event = ProtocolEvent::UserMessageSubmitted {
                session_id: "hs1".into(),
                seq,
                created_at: "2026-01-01T00:00:00Z".into(),
                text: format!("question {index}"),
                nonce: None,
                trust: None,
                attachments: Vec::new(),
            };
            store
                .append_event(
                    "hs1",
                    "userMessageSubmitted",
                    &serde_json::to_string(&event).unwrap(),
                )
                .unwrap();
        }
    }
    let app = build_router(state);
    let seqs_of = |rows: &serde_json::Value| -> Vec<i64> {
        rows.as_array()
            .unwrap()
            .iter()
            .map(|event| event["seq"].as_i64().unwrap())
            .collect()
    };

    let (status, all) = contract_call(&app, "GET", "/sessions/hs1/events/history", None).await;
    assert_eq!(status, StatusCode::OK);
    let seqs = seqs_of(&all);
    assert!(seqs.len() >= 3);
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "{seqs:?}");

    let cursor = seqs[0];
    let (_, newer) = contract_call(
        &app,
        "GET",
        &format!("/sessions/hs1/events/history?after={cursor}"),
        None,
    )
    .await;
    assert_eq!(seqs_of(&newer), seqs[1..].to_vec());
    let (_, page) = contract_call(
        &app,
        "GET",
        "/sessions/hs1/events/history?after=0&limit=1",
        None,
    )
    .await;
    assert_eq!(seqs_of(&page), vec![seqs[0]]);

    let last = *seqs.last().unwrap();
    let (_, back) = contract_call(
        &app,
        "GET",
        &format!("/sessions/hs1/events/history?before={last}&limit=2"),
        None,
    )
    .await;
    assert_eq!(
        seqs_of(&back),
        seqs[seqs.len() - 3..seqs.len() - 1].to_vec()
    );
    let (status, start) = contract_call(
        &app,
        "GET",
        &format!("/sessions/hs1/events/history?before={}&limit=5", seqs[0]),
        None,
    )
    .await;
    assert_eq!(
        (status, start),
        (StatusCode::OK, serde_json::json!([])),
        "paging back past the start is an empty page"
    );

    let (_, only) = contract_call(
        &app,
        "GET",
        "/sessions/hs1/events/history?kind=userMessageSubmitted",
        None,
    )
    .await;
    assert!(!only.as_array().unwrap().is_empty());
    assert!(only
        .as_array()
        .unwrap()
        .iter()
        .all(|event| event["$kind"] == "userMessageSubmitted"));

    let (status, missing) =
        contract_call(&app, "GET", "/sessions/never-existed/events/history", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(missing["error"], "session_not_found");
    assert_eq!(missing["sessionId"], "never-existed");
}

#[tokio::test(flavor = "multi_thread")]
async fn away_summary_clamps_its_cursor_and_caps_bullets() {
    let state = state_with_session("tr1");
    let live = state.get_session("tr1").unwrap();
    {
        let mut transcript = lock_recover(&live.transcript, "session.transcript");
        for index in 0..2 {
            transcript.push(TranscriptMessage::User {
                id: format!("u-{index}"),
                created_at: "2026-01-01T00:00:00Z".into(),
                content: format!("question {index}"),
                trust: None,
                pinned: false,
                attachments: Vec::new(),
            });
        }
    }
    let length = lock_recover(&live.transcript, "session.transcript").len();
    let app = build_router(state);

    let (_, beyond) = contract_call(
        &app,
        "GET",
        "/sessions/tr1/away-summary?sinceIndex=9999&limit=1",
        None,
    )
    .await;
    assert_eq!(beyond["sinceIndex"], length);
    assert_eq!(beyond["messageCount"], 0);
    assert_eq!(beyond["hasActivity"], false);
    let (_, limited) = contract_call(&app, "GET", "/sessions/tr1/away-summary?limit=1", None).await;
    assert_eq!(limited["bullets"].as_array().unwrap().len(), 1);
    let (status, _) = contract_call(
        &app,
        "GET",
        "/sessions/no-such-transcript/away-summary",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread")]
async fn fork_titles_and_refuses_duplicate_and_unknown_sessions() {
    let root = unique_temp_dir("contract-fork");
    let (state, storage) = contract_state(&root);
    state.create_session("fk-parent", None, &root.to_string_lossy(), "Origin", None);
    wait_for_session(&storage, "fk-parent").await;
    let app = build_router(state);

    let (status, forked) = contract_call(
        &app,
        "POST",
        "/sessions/fk-parent/fork",
        Some(serde_json::json!({"id": "fk-child", "title": "  Branch A  "})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{forked}");
    assert_eq!(forked["id"], "fk-child");
    assert_eq!(forked["title"], "Branch A");

    let (status, default_title) = contract_call(
        &app,
        "POST",
        "/sessions/fk-parent/fork",
        Some(serde_json::json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{default_title}");
    assert_eq!(default_title["title"], "Fork of Origin");
    assert!(default_title["id"].as_str().unwrap().starts_with("s-"));

    let (status, duplicate) = contract_call(
        &app,
        "POST",
        "/sessions/fk-parent/fork",
        Some(serde_json::json!({"id": "fk-child"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{duplicate}");
    assert_contract_error(&duplicate, "conflict");
    let (status, missing) = contract_call(
        &app,
        "POST",
        "/sessions/ghost-parent/fork",
        Some(serde_json::json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    assert_contract_error(&missing, "resource_not_found");
}

#[tokio::test(flavor = "multi_thread")]
async fn kill_leaves_a_dormant_row_and_is_not_repeatable() {
    let root = unique_temp_dir("contract-kill");
    let (state, storage) = contract_state(&root);
    state.create_session("ctl1", None, &root.to_string_lossy(), "Kill", None);
    wait_for_session(&storage, "ctl1").await;
    let app = build_router(state);

    let (status, killed) = contract_call(&app, "POST", "/sessions/ctl1/kill", None).await;
    assert_eq!(status, StatusCode::OK, "{killed}");
    assert_eq!(killed["killed"], true);
    let mut row_status = String::new();
    for _ in 0..200 {
        row_status = storage
            .lock()
            .await
            .get_session("ctl1")
            .unwrap()
            .expect("the row survives a kill")
            .status;
        if row_status == "dormant" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert_eq!(row_status, "dormant");
    let (status, _) = contract_call(&app, "POST", "/sessions/ctl1/kill", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread")]
async fn session_permission_modes_and_rules_keep_their_wire_contract() {
    let root = unique_temp_dir("contract-rules");
    let (state, _storage) = contract_state(&root);
    state.create_session("pm1", None, &root.to_string_lossy(), "Rules", None);
    let app = build_router(state);

    for (sent, shown) in [
        ("plan", "Plan"),
        ("accept-edits", "AcceptEdits"),
        ("auto-safe", "AutoSafe"),
    ] {
        let (status, body) = contract_call(
            &app,
            "POST",
            "/sessions/pm1/permission-mode",
            Some(serde_json::json!({"mode": sent})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, serde_json::json!({"mode": shown}));
    }
    // Bypass is refused while the workspace is untrusted.
    let (status, body) = contract_call(
        &app,
        "POST",
        "/sessions/pm1/permission-mode",
        Some(serde_json::json!({"mode": "bypass"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "bypass_refused_untrusted");
    let (status, _) = contract_call(
        &app,
        "POST",
        "/sessions/pm-ghost/permission-mode",
        Some(serde_json::json!({"mode": "ask"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let rules = "/sessions/pm1/permission-rules";
    let (_, before) = contract_call(&app, "GET", rules, None).await;
    let baseline = before["rules"].as_array().unwrap().len();
    let (status, added) = contract_call(
        &app,
        "POST",
        rules,
        Some(serde_json::json!({"pattern": "  shell(git push*)  ", "effect": "DENY"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{added}");
    assert_eq!(added["rule"]["pattern"], "shell(git push*)");
    assert_eq!(added["rule"]["effect"], "deny");
    assert_eq!(added["rule"]["source"], "session");
    assert_eq!(added["rule"]["index"], baseline);

    for bad in [
        serde_json::json!({"pattern": "   ", "effect": "allow"}),
        serde_json::json!({"pattern": "x", "effect": "sometimes"}),
    ] {
        let (status, _) = contract_call(&app, "POST", rules, Some(bad.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }
    let (status, _) = contract_call(
        &app,
        "POST",
        "/sessions/pm-ghost/permission-rules",
        Some(serde_json::json!({"pattern": "x", "effect": "allow"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = contract_call(&app, "DELETE", &format!("{rules}/9999"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = contract_call(&app, "GET", "/sessions/pm-ghost/permission-rules", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread")]
async fn persistent_rules_refuse_bad_input_and_a_bad_import_changes_nothing() {
    let root = unique_temp_dir("contract-persistent-rules");
    let (state, _storage) = contract_state(&root);
    let app = build_router(state);

    for bad in [
        serde_json::json!({"scope": "project", "pattern": "x", "effect": "allow"}),
        serde_json::json!({"scope": "galaxy", "pattern": "x", "effect": "allow"}),
        serde_json::json!({"scope": "user", "pattern": "x", "effect": "perhaps"}),
        serde_json::json!({"scope": "user", "pattern": "  ", "effect": "allow"}),
    ] {
        let (status, _) = contract_call(&app, "POST", "/permission-rules", Some(bad.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }
    for pattern in ["web_fetch", "shell(ls)"] {
        let (status, body) = contract_call(
            &app,
            "POST",
            "/permission-rules",
            Some(serde_json::json!({"scope": "user", "pattern": pattern, "effect": "ask"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    for bad in ["?scope=project", "?scope=nope"] {
        let (status, _) =
            contract_call(&app, "GET", &format!("/permission-rules{bad}"), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }

    let (_, exported) = contract_call(&app, "GET", "/permission-rules/export", None).await;
    let (status, _) = contract_call(
        &app,
        "POST",
        "/permission-rules/import",
        Some(serde_json::json!({
            "user": [
                {"pattern": "write_file", "effect": "allow"},
                {"pattern": "x", "effect": "bad effect"}
            ],
            "projects": {}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, after) = contract_call(&app, "GET", "/permission-rules/export", None).await;
    assert_eq!(after, exported, "a refused import replaces nothing");

    let (status, removed) =
        contract_call(&app, "DELETE", "/permission-rules/0?scope=user", None).await;
    assert_eq!(status, StatusCode::OK, "{removed}");
    assert_eq!(removed["removed"], true);
    assert_eq!(removed["rule"]["pattern"], "web_fetch");
    let (_, listed) = contract_call(&app, "GET", "/permission-rules?scope=user", None).await;
    assert_eq!(
        listed["rules"][0]["pattern"], "shell(ls)",
        "indices shift down"
    );
    for (uri, expected) in [
        ("/permission-rules/5?scope=user", StatusCode::NOT_FOUND),
        ("/permission-rules/0?scope=project", StatusCode::BAD_REQUEST),
        ("/permission-rules/0?scope=bogus", StatusCode::BAD_REQUEST),
    ] {
        let (status, _) = contract_call(&app, "DELETE", uri, None).await;
        assert_eq!(status, expected, "{uri}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn workspace_trust_validates_its_input_and_survives_a_restart() {
    let root = unique_temp_dir("contract-trust");
    let workspace = root.join("project");
    std::fs::create_dir_all(&workspace).unwrap();
    let workspace_text = workspace.to_string_lossy().into_owned();
    let query = format!(
        "/workspace/trust?workspaceRoot={}",
        encode_query_value(&workspace_text)
    );
    let (state, _storage) = contract_state(&root);
    let app = build_router(state);

    let (_, initial) = contract_call(&app, "GET", &query, None).await;
    assert_eq!(initial["requiresTrust"], true, "{initial}");
    assert!(initial["approvedBy"].is_null());
    let (status, set) = contract_call(
        &app,
        "PATCH",
        "/workspace/trust",
        Some(serde_json::json!({
            "workspaceRoot": workspace_text, "trust": "trusted", "approvedBy": "  qa-suite  "
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{set}");
    assert_eq!(set["trusted"], true);
    assert_eq!(set["requiresTrust"], false);
    assert_eq!(set["approvedBy"], "qa-suite");
    assert!(set["updatedAt"].is_string());
    for bad in [
        serde_json::json!({"workspaceRoot": workspace_text, "trust": "perhaps"}),
        serde_json::json!({"workspaceRoot": "   ", "trust": "trusted"}),
    ] {
        let (status, _) = contract_call(&app, "PATCH", "/workspace/trust", Some(bad.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }
    let (status, _) = contract_call(&app, "GET", "/workspace/trust?workspaceRoot=", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (restarted, _storage) = contract_state(&root);
    let app = build_router(restarted);
    let (_, after) = contract_call(&app, "GET", &query, None).await;
    assert_eq!(after["trust"], "trusted", "{after}");
    assert_eq!(after["approvedBy"], "qa-suite");
    let (_, revoked) = contract_call(
        &app,
        "PATCH",
        "/workspace/trust",
        Some(serde_json::json!({"workspaceRoot": workspace_text, "trust": "untrusted"})),
    )
    .await;
    assert_eq!(revoked["trusted"], false);
    assert_eq!(
        revoked["requiresTrust"], false,
        "an explicit untrusted decision is still a recorded decision"
    );
}

#[tokio::test]
async fn mcp_save_refuses_a_bad_scope_name_or_preset_and_writes_nothing() {
    crate::scratch_state::use_scratch_state();
    let root = unique_temp_dir("contract-mcp-refusals");
    let config = root.join("mcp.json");
    let mut state = DaemonState::new("");
    state.mcp_user_config_path = config.clone();
    let app = build_router(state);
    let server = serde_json::json!({"type": "stdio", "command": "node"});
    for body in [
        serde_json::json!({"scope": "galaxy", "name": "ok-name", "config": server}),
        serde_json::json!({"scope": "user", "name": "bad name!", "config": server}),
        serde_json::json!({
            "scope": "user", "name": "x", "config": server, "trustPreset": "not-a-preset"
        }),
    ] {
        let (status, _) = contract_call(&app, "POST", "/mcp/servers", Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    assert!(!config.exists(), "no partial writes");
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn plugin_install_over_an_installed_id_needs_overwrite() {
    crate::scratch_state::use_scratch_state();
    let plugin_dir = unique_temp_dir("contract-plugin-install");
    let source_dir = unique_temp_dir("contract-plugin-source");
    write_executable_test_plugin(
        &source_dir,
        "admin-fixture",
        false,
        serde_json::json!([]),
        serde_json::json!(["adm"]),
    );
    let app = build_router(DaemonState::new("").with_plugin_dir(plugin_dir.clone()));
    let install = |overwrite: bool| {
        serde_json::json!({
            "sourcePath": source_dir.join("admin-fixture"),
            "trustAccepted": true,
            "overwrite": overwrite
        })
    };

    let (status, body) =
        contract_call(&app, "POST", "/plugins/install", Some(install(false))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["overwritten"], false);

    let (status, body) =
        contract_call(&app, "POST", "/plugins/install", Some(install(false))).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "not silently replaced: {body}"
    );

    let (status, body) = contract_call(&app, "POST", "/plugins/install", Some(install(true))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["overwritten"], true);

    let _ = std::fs::remove_dir_all(plugin_dir);
    let _ = std::fs::remove_dir_all(source_dir);
}
