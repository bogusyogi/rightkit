use super::*;

pub fn build_router(state: DaemonState) -> Router {
    let auth_token = state.token.clone();
    let gateway_routes = crate::api_drivers::driver_capability_routes().with_state(state.clone());
    let browser_workspace_routes =
        crate::api_browser_workspace::daemon_browser_workspace_routes(state.clone());
    // Workflow control plane (WP-09 / ADR-0021): the daemon mounts the
    // workflow REST surface only when the workflow feature gate is on AND a
    // per-router state was constructed at startup (storage available). When
    // the gate is off, the routes are intentionally absent — the
    // `api_not_found` fallback 404s the request — so the desktop UI sees
    // the surface as "not installed". The per-handler 423 in
    // `api_workflows::routes` is the defence-in-depth fallback for the case
    // where the gate is on but state was not built.
    let workflow_routes = crate::api_contract::mounts_workflows(&state)
        .then(|| crate::api_workflows::build_router().with_state(automation_ctx(&state)));
    // CORS, the per-class request-rate limit and the Host and Origin checks of the owner
    // listener run in the loopback host (rightkit_daemon::loopback) before this router.
    // The origin allow-list lives in `PRODUCTION_ORIGINS` and `allowed_origins()` below;
    // loopback_adapter.rs reads them for the host config.
    // The Tauri webview always reaches the daemon via tauri://localhost. The
    // localhost:1422/5173 origins are dev-only (Vite dev server + headless QA)
    // and are compiled OUT of release binaries entirely (audit A-8 SPEC 2).
    // Same-origin requests from the embedded web UI carry no Origin header.

    let mut management_routes = Router::new()
        .merge(
            rightkit_agent_server_runtime::api_health::health_routes()
                .with_state(health_ctx(&state)),
        )
        .merge(rightkit_agent_server_extensions::api_accounts::account_routes())
        .merge(rightkit_agent_server_collaboration::api_adapt::adapt_routes())
        .merge(api_contract_routes())
        .merge(crate::api_run_changes::run_changes_routes())
        .merge(
            rightkit_agent_server_projects::api_workspace::workspace_routes()
                .with_state(projects_session_reader(&state)),
        )
        .merge(crate::api_delivery::delivery_routes())
        .merge(
            crate::api_worktree_pool::worktree_pool_routes()
                .with_state(projects_session_reader(&state)),
        )
        .merge(crate::api_drivers::driver_routes())
        .merge(crate::api_environments::environments_routes().with_state(
            crate::api_environments::EnvironmentsCtx {
                sessions: projects_session_reader(&state),
                trust: rightkit_agent_server_stores::skills_ctx::WorkspaceTrustRecords::new(
                    state.workspace_trust_store.clone(),
                    state.workspace_trust_store_path.clone(),
                ),
            },
        ))
        .merge(rightkit_agent_engine_attention::attention_routes())
        .merge(browser_workspace_routes)
        .merge(rightkit_agent_server_session_routes::api_sessions::sessions_routes())
        .merge(
            rightkit_agent_server_session_routes::api_sessions::rewind_routes()
                .with_state(state.session_control()),
        )
        .merge(compaction_archive_routes())
        .merge(context_fold_routes().with_state(state.session_reader()))
        .merge(side_question_routes().with_state(state.session_reader()))
        .merge(session_handoff_routes())
        .merge(permission_routes())
        .merge(tool_schema_routes())
        .merge(tool_invocation_routes())
        .merge(toolset_routes().with_state(automation_ctx(&state)))
        .merge(trigger_routes().with_state(automation_ctx(&state)))
        .merge(spec_routes().with_state(crate::api_specs::SpecsCtx {
            specs: state.specs.clone(),
            spec_store_path: state.spec_store_path.clone(),
            control: state.session_control(),
        }))
        .merge(execution_routes())
        .merge(recipe_routes().with_state(automation_ctx(&state)))
        .merge(local_model_routes())
        .merge(crate::hooks::hook_routes())
        .route("/internal/takeover", post(takeover_handler))
        .route("/instructions", get(get_instructions_handler))
        .route("/context/discovery", get(get_capability_discovery_handler))
        .merge(memory_routes().with_state(state.memory_ctx()))
        .merge(notification_routes().with_state(automation_ctx(&state)))
        .merge(remote_routes())
        .merge(settings_routes())
        .merge(crate::api_provider_auth::provider_auth_routes())
        .merge(rightkit_agent_server_commands::api_commands::command_routes())
        .merge(mcp_routes())
        .merge(lsp_routes())
        .merge(plugin_routes())
        .merge(skills_routes().with_state(state.skills_ctx()))
        .merge(skill_benchmark_routes().with_state(benchmarks_ctx(&state)))
        .merge(coordination_routes())
        .merge(crate::api_fs_watch::router().with_state(state.fs_watch_ctx()))
        .merge(crate::api_external_observations::routes())
        .merge(crate::api_task_list::task_list_routes())
        .merge(
            rightkit_agent_server_automation::api_schedules::schedule_routes()
                .with_state(automation_ctx(&state)),
        )
        .merge(runtime_routes().with_state(runtime_ctx(&state)))
        .merge(skillopt_routes().with_state(state.skillopt_ctx()))
        .merge(benchmark_routes().with_state(benchmarks_ctx(&state)))
        .merge(crate::api_benchmarks::soak_routes::soak_routes().with_state(benchmarks_ctx(&state)))
        .merge(rightkit_agent_server_access::api_clients::client_routes());
    if let Some(routes) = workflow_routes {
        management_routes = management_routes.merge(routes);
    }
    // Route sets only some hosts offer; each is mounted only when its host option is on, and
    // `api_contract` documents it under the same option. `data/option-gated-routes.json` lists
    // every route of each option, and `api_contract` drops them from the contract from that file.
    // VG-007 peer-team coordination: a durable shared task board, mailbox and mission log across
    // independent sessions and processes, distinct from `coordination_routes()`'s parent-child
    // subagent team definitions (see api_teams.rs module doc).
    if crate::host_options::peer_teams() {
        management_routes = management_routes.merge(crate::api_teams::peer_team_routes());
    }
    // One restricted background review request against the configured provider (a provider call).
    if crate::host_options::membrane_background_review() {
        management_routes =
            management_routes.merge(crate::api_membrane_background::membrane_background_routes());
    }
    if crate::host_options::cloud_workspaces() {
        management_routes = management_routes
            .merge(crate::api_cloud_forge::cloud_forge_routes())
            .merge(crate::api_cloud_workspaces::cloud_workspace_routes());
    }
    if crate::host_options::browser_consent_routes() {
        management_routes =
            management_routes.merge(crate::api_browser_consent::browser_consent_routes());
    }
    if crate::host_options::license_status_route() {
        management_routes =
            management_routes.merge(crate::api_license_status::license_status_routes());
    }
    if crate::host_options::guest_shares() {
        management_routes = management_routes.merge(crate::guest_shares::share_routes());
    }
    if crate::host_options::web_scoped_credential() && crate::api_web::web_client_enabled() {
        management_routes = management_routes.merge(crate::web_credentials::credential_routes());
    }
    let management_routes = management_routes
        .with_state(state)
        .layer(middleware::from_fn(
            rightkit_memory_client::api_memright::memory_request_context,
        ))
        // Gate the API behind the per-launch token (it also resolves guest bearers).
        .layer(middleware::from_fn_with_state(
            auth_token,
            crate::auth::require_token,
        ));

    let routes = management_routes.merge(gateway_routes);
    // The browser client's static files: no data, so no bearer (api_web.rs); none when the
    // host supplied no files.
    let routes = if crate::api_web::web_client_enabled() {
        routes.merge(crate::api_web::web_routes())
    } else {
        routes
    };
    routes.fallback(api_not_found)
}

// ── Handlers ──────────────────────────────────────────────────────────────────

async fn takeover_handler(State(state): State<DaemonState>) -> StatusCode {
    let _ = state.shutdown_tx.send(true);
    StatusCode::NO_CONTENT
}

/// The origins the release daemon accepts: the three Tauri webview origins and nothing else
/// (client API R23).
pub(crate) const PRODUCTION_ORIGINS: [&str; 3] = [
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
];

/// The origin list the loopback adapter hands to the loopback host's origin policy (CORS and the
/// Origin check). The release profile compiles dev origins out. These are the webview origins of
/// the Tauri shell, not product names.
pub(crate) fn allowed_origins() -> Vec<&'static str> {
    PRODUCTION_ORIGINS.to_vec()
}

async fn api_not_found() -> StatusCode {
    StatusCode::NOT_FOUND
}

/// What the health, readiness and diagnostics routes hold.
fn health_ctx(state: &DaemonState) -> rightkit_agent_server_runtime::ctx::HealthCtx {
    rightkit_agent_server_runtime::ctx::HealthCtx {
        bound_port: state.bound_port,
        database_path: state.database_path.clone(),
        denial_tracker: state.denial_tracker.clone(),
        permission_rule_store: state.permission_rule_store.clone(),
        permission_rule_store_path: state.permission_rule_store_path.clone(),
        storage: state.storage.clone(),
        engine_cfg: state.engine_cfg.clone(),
        execution_backends: state.execution_backends.clone(),
        license: state.license(),
        license_enforced: state.license_enforced,
        mcp_user_config_path: state.mcp_user_config_path.clone(),
        telegram_status: state.telegram_status.clone(),
        settings: state.settings.clone(),
    }
}

/// What the learning, observability, context and resource routes hold.
pub(crate) fn runtime_ctx(state: &DaemonState) -> rightkit_agent_server_runtime::ctx::RuntimeCtx {
    rightkit_agent_server_runtime::ctx::RuntimeCtx {
        membrane: state.membrane.clone(),
        context_degraded: state.context_degraded_reason().map(str::to_string),
        learning: state.learning.clone(),
        instincts: state.instincts.clone(),
        observations: state.observations.clone(),
        rollouts: state.rollouts.clone(),
        audit: state.audit.clone(),
        plugin_dir: state.plugin_dir.clone(),
        runtime_middleware: state.runtime_middleware.clone(),
        trajectories: state.trajectories.clone(),
        inference_scheduler: state.inference_scheduler.clone(),
        mcp_pool: state.mcp_pool.clone(),
        sessions: state.sessions.clone(),
        storage: state.storage.clone(),
        engine_cfg: state.engine_cfg.clone(),
        license: state.license(),
    }
}

/// What the benchmark, soak and skill-benchmark routes hold.
fn benchmarks_ctx(state: &DaemonState) -> rightkit_agent_server_runtime::ctx::BenchmarksCtx {
    rightkit_agent_server_runtime::ctx::BenchmarksCtx {
        audit: state.audit.clone(),
        comparisons: state.comparisons.clone(),
        storage: state.storage.clone(),
        agent_registry: state.agent_registry.clone(),
        database_path: state.database_path.clone(),
        deleted_session_ids: state.deleted_session_ids.clone(),
        engine_cfg: state.engine_cfg.clone(),
        sessions: state.sessions.clone(),
        settings: state.settings.clone(),
        token: state.token.clone(),
        skill_dirs: state.skill_dirs.clone(),
        runtime: runtime_ctx(state),
        control: state.session_control(),
    }
}

/// What the automation routes, the scheduler and the workflow dispatcher hold.
pub(crate) fn automation_ctx(
    state: &DaemonState,
) -> rightkit_agent_server_automation::ctx::AutomationCtx {
    rightkit_agent_server_automation::ctx::AutomationCtx {
        recipes: state.recipes.clone(),
        recipe_store_path: state.recipe_store_path.clone(),
        workflows_feature: state.workflows_feature,
        workflow_api_state: state.workflow_api_state.clone(),
        audit: state.audit.clone(),
        database_path: state.database_path.clone(),
        storage: state.storage.clone(),
        runtime_middleware: state.runtime_middleware.clone(),
        license: state.license(),
        control: state.session_control(),
    }
}

/// The session reader the workspace, worktree-pool and environment routes hold.
fn projects_session_reader(
    state: &DaemonState,
) -> rightkit_agent_server_live::session_reader::SessionReader {
    rightkit_agent_server_live::session_reader::SessionReader::new(
        state.sessions.clone(),
        state.storage.clone(),
        state.database_path.clone(),
    )
}

#[cfg(test)]
mod fold_route_tests {
    use super::build_router;
    use crate::scratch_state::scratch_daemon;
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;

    #[tokio::test]
    async fn fold_and_side_question_routes_stay_behind_the_token() {
        let id = "router-fold";
        let state = scratch_daemon();
        let root = std::env::temp_dir();
        drop(state.create_session(id, None, &root.to_string_lossy(), "fold", None));
        let router = build_router(state);
        let routes = [
            (
                "context-fold",
                r#"{"subtaskId":"s","startMarker":"a","endMarker":"b","summary":"c"}"#,
            ),
            ("side-question", r#"{"question":"why?"}"#),
        ];
        for (route, body) in routes {
            let request = |bearer: Option<&str>| {
                let mut request = Request::post(format!("/sessions/{id}/{route}"))
                    .header("content-type", "application/json");
                if let Some(token) = bearer {
                    request = request.header("authorization", format!("Bearer {token}"));
                }
                request.body(Body::from(body)).expect("session request")
            };

            let refused = router
                .clone()
                .oneshot(request(None))
                .await
                .expect("session route");
            assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);

            // No engine runs without a provider, so the mounted route finds no channel.
            let admitted = router
                .clone()
                .oneshot(request(Some("test-token")))
                .await
                .expect("session route");
            assert_eq!(admitted.status(), StatusCode::CONFLICT);
        }
    }

    #[tokio::test]
    async fn rewind_routes_stay_behind_the_token() {
        let id = "router-rewind";
        let state = scratch_daemon();
        let root = std::env::temp_dir();
        drop(state.create_session(id, None, &root.to_string_lossy(), "rewind", None));
        let router = build_router(state);
        let point = r#"{"point":{"text":"p","nthFromEnd":0,"createdAt":"c"}}"#;
        let routes = [
            ("POST", "rewind", point, StatusCode::CONFLICT),
            ("POST", "redo", "", StatusCode::CONFLICT),
            ("GET", "rewind/points", "", StatusCode::OK),
        ];
        for (method, route, body, expected) in routes {
            let request = |bearer: Option<&str>| {
                let mut request = Request::builder()
                    .method(method)
                    .uri(format!("/sessions/{id}/{route}"))
                    .header("content-type", "application/json");
                if let Some(token) = bearer {
                    request = request.header("authorization", format!("Bearer {token}"));
                }
                request.body(Body::from(body)).expect("session request")
            };
            let refused = router
                .clone()
                .oneshot(request(None))
                .await
                .expect("session route");
            assert_eq!(refused.status(), StatusCode::UNAUTHORIZED, "{route}");
            let admitted = router
                .clone()
                .oneshot(request(Some("test-token")))
                .await
                .expect("session route");
            assert_eq!(admitted.status(), expected, "{route}");
        }
    }

    #[tokio::test]
    async fn fs_watch_routes_stay_behind_the_token() {
        let router = build_router(scratch_daemon());
        let request = |bearer: Option<&str>| {
            let mut request = Request::get("/fs/watch/router-client/router-watch/poll");
            if let Some(token) = bearer {
                request = request.header("authorization", format!("Bearer {token}"));
            }
            request.body(Body::empty()).expect("poll request")
        };

        let refused = router
            .clone()
            .oneshot(request(None))
            .await
            .expect("poll route");
        assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);

        let admitted = router
            .oneshot(request(Some("test-token")))
            .await
            .expect("poll route");
        assert_eq!(admitted.status(), StatusCode::OK);
    }
}

#[cfg(test)]
mod leaf_route_tests {
    use super::build_router;
    use crate::scratch_state::scratch_daemon;
    use axum::{
        body::Body,
        http::{Method, Request, StatusCode},
        Router,
    };
    use tower::ServiceExt;

    async fn stays_behind_the_token(
        router: &Router,
        method: Method,
        path: &str,
        answer: StatusCode,
    ) {
        for (bearer, expected) in [
            (None, StatusCode::UNAUTHORIZED),
            (Some("test-token"), answer),
        ] {
            let mut request = Request::builder().method(method.clone()).uri(path);
            if let Some(token) = bearer {
                request = request.header("authorization", format!("Bearer {token}"));
            }
            let request = request.body(Body::empty()).expect("leaf request");
            let response = router.clone().oneshot(request).await.expect("leaf route");
            assert_eq!(response.status(), expected, "{path}");
        }
    }

    #[tokio::test]
    async fn lsp_routes_stay_behind_the_token() {
        let router = build_router(scratch_daemon());
        // The handler requires `workspaceRoot`, so the mounted route refuses the empty query.
        stays_behind_the_token(&router, Method::GET, "/lsp", StatusCode::BAD_REQUEST).await;
    }

    #[tokio::test]
    async fn local_model_routes_stay_behind_the_token() {
        let router = build_router(scratch_daemon());
        // A body without a JSON content type is refused before anything is probed.
        let refusal = StatusCode::UNSUPPORTED_MEDIA_TYPE;
        stays_behind_the_token(&router, Method::POST, "/local-models/probe", refusal).await;
    }

    #[tokio::test]
    async fn memory_routes_stay_behind_the_token() {
        let router = build_router(scratch_daemon());
        let path = "/memory/consolidation-status";
        stays_behind_the_token(&router, Method::GET, path, StatusCode::OK).await;
    }

    #[tokio::test]
    async fn skillopt_routes_stay_behind_the_token() {
        let router = build_router(scratch_daemon());
        for path in ["/runtime/skillopt/runs", "/skills/training-runs"] {
            stays_behind_the_token(&router, Method::GET, path, StatusCode::OK).await;
        }
    }

    #[tokio::test]
    async fn skills_routes_stay_behind_the_token() {
        let router = build_router(scratch_daemon());
        stays_behind_the_token(&router, Method::GET, "/skills", StatusCode::OK).await;
    }

    #[tokio::test]
    async fn a_separately_bound_route_keeps_its_bare_client_error() {
        let router = build_router(scratch_daemon());
        let request = Request::post("/memory")
            .header("authorization", "Bearer test-token")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"content":" "}"#))
            .expect("memory request");
        let response = router.oneshot(request).await.expect("memory route");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        // The `error.v1` envelope wraps the session routes only: no body was added here.
        assert!(!response.headers().contains_key("content-type"));
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("memory body");
        assert!(body.is_empty());
    }
}
