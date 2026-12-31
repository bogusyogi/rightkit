//! The harness-run integration tests, as one binary.

mod associations;
mod command_list;
mod nav;
mod preview_policy_parity;
#[cfg(feature = "update")]
mod update_busy;
mod webview_event;
mod window_state_old_file;
