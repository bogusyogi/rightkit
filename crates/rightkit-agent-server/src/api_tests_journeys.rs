// Journeys through the real router and session engine. The model is a scripted
// OpenAI-compatible endpoint on an ephemeral loopback port.

type JourneyReply = Box<dyn Fn(&serde_json::Value) -> String + Send + Sync>;

struct JourneyScript {
    reply: JourneyReply,
    seen: Mutex<Vec<serde_json::Value>>,
}

async fn journey_completion(
    State(script): State<std::sync::Arc<JourneyScript>>,
    axum::Json(body): axum::Json<serde_json::Value>,
) -> axum::response::Response {
    script.seen.lock().unwrap().push(body.clone());
    axum::response::Response::builder()
        .header("content-type", "text/event-stream")
        .body(Body::from((script.reply)(&body)))
        .unwrap()
}

fn journey_sse(delta: serde_json::Value, finish: &str) -> String {
    format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        serde_json::json!({"choices":[{"index":0,"delta":delta,"finish_reason":null}]}),
        serde_json::json!({"choices":[{"index":0,"delta":{},"finish_reason":finish}]})
    )
}

fn journey_text(text: &str) -> String {
    journey_sse(serde_json::json!({"content": text}), "stop")
}

fn journey_call(id: &str, name: &str, arguments: serde_json::Value) -> String {
    journey_sse(
        serde_json::json!({"tool_calls":[{"index":0,"id":id,"type":"function",
            "function":{"name":name,"arguments":arguments.to_string()}}]}),
        "tool_calls",
    )
}

/// Contents of the request's messages with the given role.
fn journey_messages(body: &serde_json::Value, role: &str) -> Vec<String> {
    body["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|message| message["role"] == role)
        .map(|message| match message["content"].as_str() {
            Some(text) => text.to_string(),
            None => message["content"].to_string(),
        })
        .collect()
}

/// Tool results of the request that carries the most of them.
fn journey_tool_results(seen: &[serde_json::Value]) -> Vec<String> {
    seen.iter()
        .map(|body| journey_messages(body, "tool"))
        .max_by_key(Vec::len)
        .unwrap_or_default()
}

async fn journey_state(
    root: &std::path::Path,
    reply: impl Fn(&serde_json::Value) -> String + Send + Sync + 'static,
) -> (DaemonState, std::sync::Arc<JourneyScript>) {
    // Another test of this process may have installed the authority already.
    let _ =
        rightkit_agent_coding_tools::process_resource_authority::install_process_resource_profile(
            rightkit_agent_coding_tools::process_resource_authority::ResourceProfile::Expanded,
        );
    let script = std::sync::Arc::new(JourneyScript {
        reply: Box::new(reply),
        seen: Mutex::new(Vec::new()),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let provider = axum::Router::new()
        .route("/v1/chat/completions", post(journey_completion))
        .with_state(script.clone());
    tokio::spawn(async move {
        axum::serve(listener, provider).await.unwrap();
    });
    let (state, _storage) = contract_state(root);
    let state = state.with_engine(EngineConfig {
        api_key: "test-key".into(),
        model_id: "moonshotai/kimi-k2.6".into(),
        base_url: url,
        fallback_models: vec![],
    });
    (state, script)
}

async fn journey_eventually<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    for _ in 0..6000 {
        if let Some(value) = probe() {
            return value;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

async fn journey_start(app: &axum::Router, session: serde_json::Value, prompt: &str) {
    let id = session["id"].as_str().unwrap().to_string();
    let (status, body) = contract_call(app, "POST", "/sessions", Some(session)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = contract_call(
        app,
        "POST",
        &format!("/sessions/{id}/messages"),
        Some(serde_json::json!({"text": prompt})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn journey_wait_answer(state: &DaemonState, id: &str, text: &str) {
    let live = state.get_session(id).unwrap();
    journey_eventually(text, || {
        lock_recover(&live.transcript, "journey.transcript")
            .iter()
            .any(|message| {
                matches!(message, TranscriptMessage::Assistant { content, .. } if content.contains(text))
            })
            .then_some(())
    })
    .await;
}

// ── MCP over stdio ─────────────────────────────────────────────────────────

const JOURNEY_MCP_STUB: &str = "AGENT_SERVER_TEST_MCP_STUB";

/// Not a test of its own: with the variable set, this test executable is the
/// stdio MCP server. The harness's own stdout lines are not JSON and ignored.
#[test]
fn journey_mcp_stub_server() {
    use std::io::{BufRead, Write};
    let Ok(mode) = std::env::var(JOURNEY_MCP_STUB) else {
        return;
    };
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    let mut out = std::io::stdout().lock();
    while let Some(Ok(line)) = lines.next() {
        let Ok(request) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let Some(id) = request.get("id").cloned() else {
            continue;
        };
        let result = match request["method"].as_str().unwrap_or_default() {
            "initialize" => serde_json::json!({
                "protocolVersion": request["params"]["protocolVersion"],
                "capabilities": {"tools": {}, "elicitation": {"form": {}}},
                "serverInfo": {"name": "stub", "version": "1.0.0"}
            }),
            "tools/list" => serde_json::json!({"tools": [
                {"name": "echo", "description": "echo text back",
                 "inputSchema": {"type":"object","properties":{"text":{"type":"string"}}},
                 "annotations": {"readOnlyHint": true}},
                {"name": "collect", "description": "collect value",
                 "inputSchema": {"type":"object"}, "annotations": {"readOnlyHint": true}}
            ]}),
            "tools/call" if mode == "crash" => std::process::exit(3),
            "tools/call" if request["params"]["name"] == "collect" => {
                // The server request reuses the call's id on purpose: the two
                // JSON-RPC directions must not consume each other's waiter.
                writeln!(
                    out,
                    "{}",
                    serde_json::json!({"jsonrpc":"2.0","id":id,"method":"elicitation/create",
                        "params":{"mode":"form","message":"Enter verification code",
                            "requestedSchema":{"type":"object",
                                "properties":{"code":{"type":"string"}},"required":["code"]}}})
                )
                .unwrap();
                out.flush().unwrap();
                let response = loop {
                    let line = lines.next().expect("elicitation response").unwrap();
                    let candidate: serde_json::Value = serde_json::from_str(&line).unwrap();
                    if candidate.get("method").is_none() && candidate["id"] == id {
                        break candidate;
                    }
                };
                let code = response["result"]["content"]["code"]
                    .as_str()
                    .unwrap_or_default();
                serde_json::json!({"content":[{"type":"text","text":format!("accepted:{code}")}],
                    "isError": false})
            }
            "tools/call" => serde_json::json!({"content":[{"type":"text","text":format!(
                "ECHO[{mode}]:{}",
                request["params"]["arguments"]["text"].as_str().unwrap_or("")
            )}], "isError": false}),
            _ => serde_json::json!({}),
        };
        writeln!(
            out,
            "{}",
            serde_json::json!({"jsonrpc":"2.0","id":id,"result":result})
        )
        .unwrap();
        out.flush().unwrap();
    }
}

fn journey_mcp_entry(mode: &str) -> serde_json::Value {
    let module = module_path!();
    let module = module.split_once("::").map_or(module, |(_, rest)| rest);
    serde_json::json!({
        "type": "stdio",
        "command": std::env::current_exe().unwrap().to_string_lossy(),
        "args": ["--exact", format!("{module}::journey_mcp_stub_server"),
                 "--nocapture", "--test-threads", "1"],
        "env": {JOURNEY_MCP_STUB: mode}
    })
}

/// A session config naming only stub servers. `context7` is overridden so the
/// built-in default never downloads anything.
fn journey_mcp_session(
    root: &std::path::Path,
    id: &str,
    mut servers: serde_json::Value,
) -> serde_json::Value {
    servers["context7"] = journey_mcp_entry("fallback");
    let config = root.join("mcp.json");
    std::fs::write(
        &config,
        serde_json::json!({"mcpServers": servers}).to_string(),
    )
    .unwrap();
    serde_json::json!({
        "id": id, "title": id, "workspaceRoot": root, "permissionMode": "bypass",
        "allowedTools": ["list_mcp_tools", "mcp_call"], "mcpConfig": config,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn stdio_mcp_tools_are_called_and_a_crashing_server_leaves_healthy_ones_working() {
    let root = tempfile::tempdir().unwrap();
    let (state, script) = journey_state(root.path(), |body| {
        match journey_messages(body, "tool").len() {
            0 => journey_call(
                "m0",
                "mcp_call",
                serde_json::json!({"name":"mcp__flaky__echo","arguments":{"text":"x"}}),
            ),
            1 => journey_call(
                "m1",
                "mcp_call",
                serde_json::json!({"name":"mcp__stub__echo","arguments":{"text":"hello-mcp"}}),
            ),
            2 => journey_call(
                "m2",
                "mcp_call",
                serde_json::json!({"name":"mcp__nosuch__x","arguments":{}}),
            ),
            _ => journey_text("MCP-DONE"),
        }
    })
    .await;
    let app = build_router(state.clone());
    let servers = serde_json::json!({
        "stub": journey_mcp_entry("user"),
        "flaky": journey_mcp_entry("crash"),
    });
    journey_start(
        &app,
        journey_mcp_session(root.path(), "mcp-stdio", servers),
        "use mcp",
    )
    .await;
    journey_wait_answer(&state, "mcp-stdio", "MCP-DONE").await;

    let seen = script.seen.lock().unwrap();
    let results = journey_tool_results(&seen);
    assert_eq!(results.len(), 3, "{results:?}");
    assert!(results[0].contains("MCP call failed"), "{}", results[0]);
    assert!(
        results[1].contains("ECHO[user]:hello-mcp"),
        "{}",
        results[1]
    );
    assert!(results[2].contains("tool not found"), "{}", results[2]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_mcp_elicitation_pauses_the_tool_turn_until_a_valid_answer_arrives() {
    let root = tempfile::tempdir().unwrap();
    let (state, script) = journey_state(root.path(), |body| {
        match journey_messages(body, "tool").len() {
            0 => journey_call(
                "e0",
                "mcp_call",
                serde_json::json!({"name":"mcp__elicitor__collect","arguments":{}}),
            ),
            _ => journey_text("ELICITATION-COMPLETE"),
        }
    })
    .await;
    let app = build_router(state.clone());
    let servers = serde_json::json!({"elicitor": journey_mcp_entry("user")});
    journey_start(
        &app,
        journey_mcp_session(root.path(), "mcp-elicit", servers),
        "collect code",
    )
    .await;
    let live = state.get_session("mcp-elicit").unwrap();
    let (request_id, schema) = journey_eventually("pending elicitation", || {
        lock_recover(&live.pending_elicitations, "journey.elicitations")
            .iter()
            .next()
            .map(|(key, pending)| (key.clone(), pending.requested_schema.clone()))
    })
    .await;
    assert!(request_id.starts_with("elicitor:"), "{request_id}");
    assert_eq!(schema.unwrap()["required"][0], "code");
    assert_eq!(
        script.seen.lock().unwrap().len(),
        1,
        "the tool turn waits for the operator"
    );

    let resolve = "/sessions/mcp-elicit/resolve-elicitation";
    let (status, _) = contract_call(
        &app,
        "POST",
        resolve,
        Some(serde_json::json!({"requestId": request_id, "action": "accept", "content": {}})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "the answer must satisfy the requested schema"
    );
    let answer = serde_json::json!({
        "requestId": request_id, "action": "accept", "content": {"code": "4821"}
    });
    let (status, body) = contract_call(&app, "POST", resolve, Some(answer.clone())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = contract_call(&app, "POST", resolve, Some(answer)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "an answer is used once");

    journey_wait_answer(&state, "mcp-elicit", "ELICITATION-COMPLETE").await;
    let seen = script.seen.lock().unwrap();
    let results = journey_tool_results(&seen);
    assert!(results[0].contains("accepted:4821"), "{results:?}");
}

#[tokio::test]
async fn deleting_a_session_releases_its_pending_elicitation() {
    let root = unique_temp_dir("journey-elicit-delete");
    let (state, storage) = contract_state(&root);
    let live = state.create_session("el-del", None, &root.to_string_lossy(), "Delete", None);
    wait_for_session(&storage, "el-del").await;
    let (response, _waiting) = tokio::sync::oneshot::channel();
    lock_recover(&live.pending_elicitations, "journey.elicitations").insert(
        "elicitor:1".into(),
        PendingElicitation {
            response,
            requested_schema: None,
        },
    );
    let app = build_router(state);
    let (status, body) = contract_call(&app, "DELETE", "/sessions/el-del", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = contract_call(
        &app,
        "POST",
        "/sessions/el-del/resolve-elicitation",
        Some(serde_json::json!({"requestId": "elicitor:1", "action": "cancel"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// ── Plan approval ──────────────────────────────────────────────────────────

async fn journey_resolve_plan(approved: bool) -> (bool, rightkit_agent_policy::PermissionMode) {
    use rightkit_agent_coding_tools::PlanExit;
    use rightkit_agent_policy::PermissionMode;
    let state = state_with_session("plan-journey");
    let live = state.get_session("plan-journey").unwrap();
    let (mode_tx, mode_rx) = tokio::sync::watch::channel(PermissionMode::Plan);
    let exit = crate::plan_exit::DaemonPlanExit {
        session_id: "plan-journey".into(),
        conduit: live.conduit.clone(),
        pending: live.pending_plans.clone(),
        permission_mode_tx: mode_tx,
        context_reset: std::sync::Arc::new(Mutex::new(None)),
    };
    let presented = tokio::spawn(exit.present("1. create the file".into()));
    let plan_id = journey_eventually("presented plan", || {
        lock_recover(&live.pending_plans, "journey.plans")
            .keys()
            .next()
            .cloned()
    })
    .await;
    assert!(!presented.is_finished(), "the tool waits for the operator");
    let app = build_router(state);
    let uri = "/sessions/plan-journey/resolve-plan";
    let (status, _) = contract_call(
        &app,
        "POST",
        uri,
        Some(serde_json::json!({"planId": "plan-unknown", "approved": true})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let decision = serde_json::json!({"planId": plan_id, "approved": approved});
    let (status, body) = contract_call(&app, "POST", uri, Some(decision.clone())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["resolved"], true, "{body}");
    assert_eq!(body["approved"], approved, "{body}");
    let (status, _) = contract_call(&app, "POST", uri, Some(decision)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a plan resolves once");
    let outcome = presented.await.unwrap().unwrap();
    let mode = *mode_rx.borrow();
    (outcome, mode)
}

#[tokio::test]
async fn approving_a_presented_plan_leaves_plan_mode() {
    assert_eq!(
        journey_resolve_plan(true).await,
        (true, rightkit_agent_policy::PermissionMode::AcceptEdits)
    );
}

#[tokio::test]
async fn rejecting_a_presented_plan_keeps_plan_mode() {
    assert_eq!(
        journey_resolve_plan(false).await,
        (false, rightkit_agent_policy::PermissionMode::Plan)
    );
}

// ── Subagents ──────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn spawned_children_answer_the_parent_and_never_see_each_others_task() {
    let root = tempfile::tempdir().unwrap();
    let (state, script) = journey_state(root.path(), |body| {
        let task = journey_messages(body, "user").join("\n");
        if task.contains("CHILD-TASK-ALPHA") {
            return journey_text("child-final-ALPHA");
        }
        if task.contains("CHILD-TASK-BRAVO") {
            return journey_text("child-final-BRAVO");
        }
        let spawn = |id: &str, task: &str| {
            journey_call(
                id,
                "spawn_subagent",
                serde_json::json!({"role": "planner", "task": task}),
            )
        };
        match journey_messages(body, "tool").len() {
            0 => spawn("c1", "CHILD-TASK-ALPHA"),
            1 => spawn("c2", "CHILD-TASK-BRAVO"),
            _ => journey_text("PARENT-DONE"),
        }
    })
    .await;
    let app = build_router(state.clone());
    journey_start(
        &app,
        serde_json::json!({"id": "parent-journey", "title": "Parent", "workspaceRoot": root.path(),
            "permissionMode": "bypass", "allowedTools": ["spawn_subagent"], "noMcp": true}),
        "delegate twice",
    )
    .await;
    journey_wait_answer(&state, "parent-journey", "PARENT-DONE").await;

    let children = lock_recover(&state.sessions, "journey.sessions")
        .values()
        .filter(|session| session.parent_session_id.as_deref() == Some("parent-journey"))
        .count();
    assert_eq!(children, 2, "each spawn is its own child session");
    let seen = script.seen.lock().unwrap();
    let parent_results = journey_tool_results(&seen).join("\n");
    assert!(
        parent_results.contains("child-final-ALPHA"),
        "{parent_results}"
    );
    assert!(
        parent_results.contains("child-final-BRAVO"),
        "{parent_results}"
    );
    for request in seen.iter() {
        if journey_messages(request, "user")
            .join("\n")
            .contains("CHILD-TASK-BRAVO")
        {
            let whole = request["messages"].to_string();
            assert!(!whole.contains("child-final-ALPHA"), "{whole}");
        }
    }
}

#[tokio::test]
async fn subagent_supervision_reaches_only_the_callers_own_children() {
    use rightkit_agent_coding_tools::{SubagentSupervisor, SubagentTerminalStatus};
    let root = unique_temp_dir("journey-supervision");
    let (state, storage) = contract_state(&root);
    let workspace = root.to_string_lossy().to_string();
    state.create_session("sup1", None, &workspace, "Parent", None);
    state.create_session("kid1", None, &workspace, "Child", Some("sup1"));
    state.create_session("stranger", None, &workspace, "Other", None);
    for id in ["sup1", "kid1", "stranger"] {
        wait_for_session(&storage, id).await;
    }
    storage
        .lock()
        .await
        .update_session_status("kid1", "completed", "2026-01-01T00:00:00Z")
        .unwrap();
    let supervisor = DaemonSubagentSupervisor::new(state);

    let outcomes = supervisor
        .wait_for("sup1", vec!["kid1".into()], Some(2000))
        .await
        .unwrap();
    assert_eq!(outcomes[0].agent_path, "kid1");
    assert_eq!(outcomes[0].status, SubagentTerminalStatus::Completed);

    for outside in ["stranger", "not-a-child-of-this-session", "  "] {
        assert!(
            supervisor
                .wait_for("sup1", vec![outside.into()], Some(2000))
                .await
                .is_err(),
            "wait on {outside:?}"
        );
        assert!(
            supervisor
                .interrupt_subtree("sup1", outside.into(), None)
                .await
                .is_err(),
            "interrupt of {outside:?}"
        );
    }
}

// ── Slash commands and plugins ─────────────────────────────────────────────

async fn journey_slash(app: &axum::Router, input: &str) -> (bool, String) {
    let (status, body) = contract_call(
        app,
        "POST",
        "/commands/execute",
        Some(serde_json::json!({"input": input})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    (
        body["success"].as_bool().unwrap(),
        body["output"].as_str().unwrap().to_string(),
    )
}

async fn journey_command_names(app: &axum::Router) -> Vec<String> {
    let (status, rows) = contract_call(app, "GET", "/commands", None).await;
    assert_eq!(status, StatusCode::OK, "{rows}");
    rows.as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["name"].as_str().map(str::to_string))
        .collect()
}

#[tokio::test]
async fn a_builtin_command_beats_a_plugin_and_unknown_input_is_reported() {
    crate::scratch_state::use_scratch_state();
    let plugins = unique_temp_dir("journey-shadow");
    write_executable_test_plugin(
        &plugins,
        "shadow",
        true,
        serde_json::json!([]),
        serde_json::json!(["help"]),
    );
    let app = build_router(DaemonState::new("").with_plugin_dir(plugins));
    let (ok, output) = journey_slash(&app, "/help").await;
    assert!(ok && !output.contains("command:help"), "{output}");
    let (ok, output) = journey_slash(&app, "/definitely-not-a-command").await;
    assert!(!ok && output.contains("Unknown command"), "{output}");
    let (ok, output) = journey_slash(&app, "not a slash command").await;
    assert!(!ok && output.contains("Not a slash command"), "{output}");
}

#[tokio::test]
async fn disabling_and_removing_a_plugin_leaves_no_stale_command() {
    crate::scratch_state::use_scratch_state();
    let plugins = unique_temp_dir("journey-reload");
    write_executable_test_plugin(
        &plugins,
        "echoer",
        true,
        serde_json::json!([]),
        serde_json::json!(["echoit"]),
    );
    let app = build_router(DaemonState::new("").with_plugin_dir(plugins.clone()));
    assert!(journey_slash(&app, "/echoit")
        .await
        .1
        .contains("command:echoit"));

    let (status, body) = contract_call(&app, "POST", "/plugins/echoer/disable", None).await;
    assert!(status.is_success(), "{body}");
    assert!(!journey_command_names(&app)
        .await
        .contains(&"echoit".to_string()));
    let (ok, output) = journey_slash(&app, "/echoit").await;
    assert!(!ok && output.contains("Unknown command"), "{output}");
    let (status, body) = contract_call(&app, "POST", "/plugins/echoer/enable", None).await;
    assert!(status.is_success(), "{body}");
    assert!(journey_slash(&app, "/echoit").await.0);

    std::fs::remove_dir_all(plugins.join("echoer")).unwrap();
    let (status, body) =
        contract_call(&app, "POST", "/plugins/reload", Some(serde_json::json!({}))).await;
    assert!(status.is_success(), "{body}");
    assert_eq!(body["count"], 0, "{body}");
    assert!(!journey_command_names(&app)
        .await
        .contains(&"echoit".to_string()));
}

// ── Stored sessions and schedules ──────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn rename_archive_and_delete_are_read_back_from_storage_by_a_new_daemon() {
    crate::scratch_state::use_scratch_state();
    let root = unique_temp_dir("journey-persisted");
    let (state, storage) = contract_state(&root);
    state.create_session("cl-parent", None, &root.to_string_lossy(), "Before", None);
    wait_for_session(&storage, "cl-parent").await;
    let app = build_router(state);
    for patch in [
        serde_json::json!({"title": "After rename"}),
        serde_json::json!({"status": "archived"}),
    ] {
        let (status, body) = contract_call(&app, "PATCH", "/sessions/cl-parent", Some(patch)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    let restarted = build_router(DaemonState::new("").with_storage(storage.clone()));
    let (_, rows) = contract_call(&restarted, "GET", "/sessions?status=archived", None).await;
    let row = contract_row(&rows, "cl-parent").expect("persisted row");
    assert_eq!(row["title"], "After rename");
    assert_eq!(row["status"], "archived");
    let (status, body) = contract_call(&restarted, "DELETE", "/sessions/cl-parent", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["deleted"], true);
    assert!(storage
        .lock()
        .await
        .get_session("cl-parent")
        .unwrap()
        .is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fork_is_searchable_and_exports_the_conversation_as_markdown_and_html() {
    let root = tempfile::tempdir().unwrap();
    let (state, _script) = journey_state(root.path(), |_| journey_text("FORK-ANSWER-42")).await;
    let app = build_router(state.clone());
    journey_start(
        &app,
        serde_json::json!({"id": "fk-source", "title": "Conversation source",
            "workspaceRoot": root.path(), "permissionMode": "bypass", "noMcp": true}),
        "FORK-QUESTION-42",
    )
    .await;
    journey_wait_answer(&state, "fk-source", "FORK-ANSWER-42").await;
    let (status, body) = contract_call(
        &app,
        "POST",
        "/sessions/fk-source/fork",
        Some(serde_json::json!({"id": "fk-copy"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (_, rows) = contract_call(
        &app,
        "GET",
        "/sessions?q=conversation%20source&sort=title&order=asc",
        None,
    )
    .await;
    assert!(contract_row(&rows, "fk-source").is_some(), "{rows}");
    assert!(contract_row(&rows, "fk-copy").is_some(), "{rows}");
    for (format, marker) in [("markdown", "FORK-ANSWER-42"), ("html", "<article>")] {
        let (status, export) = contract_call(
            &app,
            "GET",
            &format!("/sessions/fk-copy/export?format={format}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{export}");
        assert_eq!(export["format"], format);
        let content = export["content"].as_str().unwrap();
        assert!(content.contains(marker), "{content}");
        assert!(content.contains("FORK-QUESTION-42"), "{content}");
        assert!(content.contains("FORK-ANSWER-42"), "{content}");
    }
}

#[tokio::test]
async fn a_paused_schedule_refuses_to_run_and_an_unknown_one_is_404() {
    crate::scratch_state::use_scratch_state();
    let root = unique_temp_dir("journey-paused-schedule");
    write_schedule_fixture(&root);
    let _trust = trust_test_workspaces(&[root.as_path()]);
    let app = build_router(DaemonState::new(""));
    let query = encode_query_value(&root.to_string_lossy());
    let call = |action: &str| format!("/schedules/{action}?workspaceRoot={query}");
    let (status, body) = contract_call(&app, "POST", &call("daily-review/pause"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = contract_call(&app, "POST", &call("daily-review/run"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, body) = contract_call(&app, "GET", &call("ghost/runs"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

// ── ACP bridge ─────────────────────────────────────────────────────────────

#[derive(Clone, Default)]
struct JourneyWriter(std::sync::Arc<Mutex<Vec<u8>>>);

impl std::io::Write for JourneyWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_acp_prompt_for_an_unknown_session_errors_without_reaching_the_model() {
    let root = tempfile::tempdir().unwrap();
    let (state, script) = journey_state(root.path(), |_| journey_text("unused")).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = build_router(state);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let prompt = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"session/prompt",
        "params":{"sessionId":"no-such-session","prompt":[{"type":"text","text":"x"}]}});
    let writer = JourneyWriter::default();
    crate::acp::run_reader(
        std::io::Cursor::new(format!("{prompt}\n")),
        writer.clone(),
        crate::acp::config::AcpServerOptions { port, token: None },
    )
    .await;
    let output = String::from_utf8(writer.0.lock().unwrap().clone()).unwrap();
    let reply = output
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|reply| reply["id"] == 1)
        .unwrap_or_else(|| panic!("no reply: {output}"));
    assert!(!reply["error"].is_null(), "{reply}");
    assert!(script.seen.lock().unwrap().is_empty());
}
