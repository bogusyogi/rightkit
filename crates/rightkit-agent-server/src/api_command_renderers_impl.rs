use rightkit_agent_skills::{CommandAction, CommandResult};
use std::path::PathBuf;

use crate::api::{discover_instruction_files, load_workspace_task_records, workspace_tasks_path};
use crate::api::{lock_recover, DaemonState};
use crate::api_benchmarks::{
    benchmark_history_json, benchmark_proof_json, run_terminal_bench_task, TerminalBenchRunRequest,
};
use crate::api_command_mcp::configured_mcp_server_count;
use crate::api_plugins::plugin_manifests_with_roots;
use crate::api_schedules::{
    load_api_schedule_runs, load_api_schedules, schedule_runs_for, schedules_store_path,
};
use crate::api_skills::render_skills_command;

#[path = "api_command_renderers_runtime.rs"]
mod api_command_renderers_runtime;
pub(crate) use api_command_renderers_runtime::*;
#[path = "api_command_renderers_schedules.rs"]
mod api_command_renderers_schedules;
pub(crate) use api_command_renderers_schedules::*;
#[path = "api_command_renderers_specs_dispatch.rs"]
mod api_command_renderers_specs_dispatch;
pub(crate) use api_command_renderers_specs_dispatch::*;
#[path = "api_command_renderers_specs_core.rs"]
mod api_command_renderers_specs_core;
use api_command_renderers_specs_core::*;
#[path = "api_command_renderers_specs_plan.rs"]
mod api_command_renderers_specs_plan;
use api_command_renderers_specs_plan::*;
#[path = "api_command_renderers_specs_helpers.rs"]
mod api_command_renderers_specs_helpers;
use api_command_renderers_specs_helpers::*;
#[path = "api_command_renderers_skills_plugins.rs"]
mod api_command_renderers_skills_plugins;
pub(crate) use api_command_renderers_skills_plugins::*;
#[path = "api_command_renderers_shared.rs"]
mod api_command_renderers_shared;
pub(crate) use api_command_renderers_shared::*;
