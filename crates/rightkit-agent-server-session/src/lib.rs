//! Sessions: transcript recovery, interrupted tool effects, reminders and turn commands; live
//! session ownership, budgets and rewind; session preparation, skills, defaults and prompts.
use rightkit_agent_server_contract::{host_options, store_write};
use rightkit_agent_server_host::{harness_options, host_identity};
use rightkit_agent_server_provider::{inference_runtime, provider_client};
use rightkit_agent_server_tools::session_tool_catalog;
use rightkit_agent_server_workspace::git_workspace;

pub mod accounts;
pub mod agent_roster;
pub mod async_inbox_feed;
pub mod budget;
pub mod context_fold;
pub mod daemon_self_review;
pub mod defaults;
pub mod events;
pub mod execution;
pub mod goal_terminal;
pub mod handoff;
pub mod invocations;
pub mod live_commands;
pub mod live_session;
pub mod plan_exit;
pub mod plugin_middleware;
pub mod pre_gate;
pub mod presence;
pub mod prompt;
pub mod rehydrate;
pub mod reminders;
pub mod resume_refusal;
pub mod rewind;
pub mod session_config;
pub mod session_end;
pub mod session_reader;
pub mod side_question;
pub mod signals;
pub mod skills;
pub mod steering;
pub mod worktrees;
