//! The harness-run integration tests, as one binary.

mod command_list;
mod preview_policy_parity;
mod unset_owner_reveal;
mod unset_owner_single_instance;
#[cfg(feature = "update")]
mod update_busy;
mod webview_event;
mod window_state_old_file;
