//! One program for the tests that change nothing shared by their process, so the crate links once for them all.
mod adopted_identity;
mod exit_observation;
#[cfg(windows)]
mod file_holders;
mod membrane_process;
mod output_capture;
mod restart_health;
mod reveal_scope;
mod supervision_primitives;
mod tree_members_console_host_e2e;
mod unix_process_group;
