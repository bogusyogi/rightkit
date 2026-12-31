//! Concrete agent daemon state, session lifecycle, routing and orchestration.

use drivers as api_drivers;
use plugins as api_plugins;
use rightkit_agent_server_contract::{
    host_options, model_policy, project_binding, session_lease, store_write,
};
use rightkit_agent_server_driver::{cli_recovery_runtime, driver_host_runtime};
use rightkit_agent_server_host::{github_signin, harness_options, host_identity, license, startup};
use rightkit_agent_server_live::{presence as api_clients, rewind, signals};
use rightkit_agent_server_log::{
    audit, effect_receipt_sink, native_transcript_exporter, observation, rollout_store,
    run_origin_storage, trajectory, user_rules,
};
use rightkit_agent_server_provider::{inference_runtime, provider_client};
use rightkit_agent_server_services::{
    archives as api_compaction_archives, hooks, lessons as learning,
    notifications as api_notifications, project as api_skills, watch as api_fs_watch,
};
use rightkit_agent_server_session::invocations as api_tool_invocations;
use rightkit_agent_server_session::{
    agent_roster, async_inbox_feed, daemon_self_review, goal_terminal, live_commands, plan_exit,
    pre_gate, rehydrate, resume_refusal,
};
use rightkit_agent_server_stores::api_stores;
use rightkit_agent_server_stores::api_stores as api_specs;
use rightkit_agent_server_supervision::daemon;
use rightkit_agent_server_tools::profiles as api_toolsets;
use rightkit_agent_server_tools::{
    approval_binding, code_mode_context, permission_rules_check, session_tool_catalog,
};
use rightkit_agent_server_workflow::workflow::state as api_workflows;
use rightkit_agent_server_workspace::{changes as api_run_changes, managed as api_environments};
use rightkit_agent_server_workspace::{completion_tests, git_workspace};

pub mod cli_delegation;
pub mod daemon_state;
pub mod drivers;
pub mod idle_fence;
pub mod orchestrator;
pub mod plugins;
pub mod router_seam;
pub mod session_reader;
pub mod session_release;
#[cfg(feature = "benchmarks")]
pub mod session_teardown;
pub mod telegram_task;

#[path = "state_api.rs"]
pub mod api;

#[cfg(any(test, feature = "test-support"))]
pub mod scratch_state;
