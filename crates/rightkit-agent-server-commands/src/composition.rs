//! Builds the narrow contexts the route crates hold from the daemon state. Commands, the console
//! and the server all compose routes, so the builders live here once.
use rightkit_agent_server_state::api::DaemonState;

/// What the health, readiness and diagnostics routes hold.
pub fn health_ctx(state: &DaemonState) -> rightkit_agent_server_runtime::ctx::HealthCtx {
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
pub fn runtime_ctx(state: &DaemonState) -> rightkit_agent_server_runtime::ctx::RuntimeCtx {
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
pub fn benchmarks_ctx(state: &DaemonState) -> rightkit_agent_server_runtime::ctx::BenchmarksCtx {
    rightkit_agent_server_runtime::ctx::BenchmarksCtx {
        audit: state.audit.clone(),
        comparisons: state.benchmark_comparisons(),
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
pub fn automation_ctx(state: &DaemonState) -> rightkit_agent_server_automation::ctx::AutomationCtx {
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

/// What the session and driver routes hold.
pub fn session_routes_ctx(
    state: &DaemonState,
) -> rightkit_agent_server_session_routes::ctx::SessionRoutesCtx {
    rightkit_agent_server_session_routes::ctx::SessionRoutesCtx {
        storage: state.storage.clone(),
        sessions: state.sessions.clone(),
        deleted_session_ids: state.deleted_session_ids.clone(),
        bound_port: state.bound_port,
        database_path: state.database_path.clone(),
        storage_open_failure: state.storage_open_failure.clone(),
        cli_registry: state.cli_registry.clone(),
        driver_host: state.driver_host.clone(),
        driver_authority_lock: state.driver_authority_lock.clone(),
        cli_executor: state.cli_executor.clone(),
        qualification_bindings: state.qualification_bindings.clone(),
        cli_recovery_live_generations: state.cli_recovery_live_generations.clone(),
        cli_bridge: state.cli_bridge.clone(),
        cli_delegation_policies: state.cli_delegation_policies.clone(),
        cli_delegation_policy: state.cli_delegation_policy.clone(),
        specs: state.specs.clone(),
        spec_store_path: state.spec_store_path.clone(),
        memory_backend: state.memory_backend.clone(),
        permission_rule_store: state.permission_rule_store.clone(),
        permission_rule_store_path: state.permission_rule_store_path.clone(),
        transcript_exporter: state.transcript_exporter.clone(),
        execution_backends: state.execution_backends.clone(),
        license: state.license(),
        trust: rightkit_agent_server_contract::skills_ctx::WorkspaceTrustRecords::new(
            state.workspace_trust_store.clone(),
            state.workspace_trust_store_path.clone(),
        ),
        control: state.session_control(),
    }
}

/// What the access routes and the client supervisor hold.
pub fn access_ctx(state: &DaemonState) -> rightkit_agent_server_access::ctx::AccessCtx {
    rightkit_agent_server_access::ctx::AccessCtx {
        sessions: state.sessions.clone(),
        presence: state.presence.clone(),
        permission_rule_store: state.permission_rule_store.clone(),
        permission_rule_store_path: state.permission_rule_store_path.clone(),
        permission_denials: state.permission_denials.clone(),
        permission_denial_store_path: state.permission_denial_store_path.clone(),
        workspace_trust_store: state.workspace_trust_store.clone(),
        workspace_trust_store_path: state.workspace_trust_store_path.clone(),
        license: state.license(),
        control: state.session_control(),
    }
}

/// What the collaboration routes and the daily analyzer hold.
pub fn collaboration_ctx(
    state: &DaemonState,
) -> rightkit_agent_server_collaboration::ctx::CollaborationCtx {
    rightkit_agent_server_collaboration::ctx::CollaborationCtx {
        storage: state.storage.clone(),
        sessions: state.sessions.clone(),
        database_path: state.database_path.clone(),
        live_teams: state.live_teams.clone(),
        team_store_path: state.team_store_path.clone(),
        message_history: state.message_history.clone(),
        message_store_path: state.message_store_path.clone(),
        telegram_status: state.telegram_status.clone(),
        license_gate: state.license_gate.clone(),
        license_enforced: state.license_enforced,
        engine_cfg: state.engine_cfg.clone(),
        token: state.token.clone(),
        bound_port: state.bound_port,
        runtime_middleware: state.runtime_middleware.clone(),
        learning: state.learning.clone(),
        memory_consolidation_status: state.memory_consolidation_status.clone(),
        workspace_trust_store: state.workspace_trust_store.clone(),
        license: state.license(),
        control: state.session_control(),
    }
}

/// What the extension routes hold.
pub fn extensions_ctx(state: &DaemonState) -> rightkit_agent_server_extensions::ctx::ExtensionsCtx {
    rightkit_agent_server_extensions::ctx::ExtensionsCtx {
        storage: state.storage.clone(),
        sessions: state.sessions.clone(),
        settings: state.settings.clone(),
        plugin_dir: state.plugin_dir.clone(),
        plugin_marketplace_path: state.plugin_marketplace_path.clone(),
        mcp_user_config_path: state.mcp_user_config_path.clone(),
        execution_backends: state.execution_backends.clone(),
        session_plugin_activations: state.session_plugin_activations.clone(),
        provider_extensions: state.provider_extensions.clone(),
        mcp_pool: state.mcp_pool.clone(),
        tool_invocation_cancellations: state.tool_invocation_cancellations.clone(),
        external_observations: state.external_observations.clone(),
        inference_scheduler: state.inference_scheduler.clone(),
        agent_registry: state.agent_registry.clone(),
        runtime_middleware: state.runtime_middleware.clone(),
        license: state.license(),
        control: state.session_control(),
    }
}

/// What the SkillOpt routes hold.
pub fn skillopt_ctx(state: &DaemonState) -> rightkit_agent_server_runtime::ctx::SkillOptCtx {
    rightkit_agent_server_runtime::ctx::SkillOptCtx {
        skillopt_runs: state.skillopt_runs.clone(),
        skillopt_store_path: state.skillopt_store_path.clone(),
        license: state.license(),
    }
}
