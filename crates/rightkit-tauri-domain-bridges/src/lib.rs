//! Optional Tauri command bridges, split out of `rightkit-tauri-shell`.

#[cfg(feature = "agent-room")]
pub mod agent_room;
#[cfg(feature = "cli-accounts")]
pub mod cli_accounts;
