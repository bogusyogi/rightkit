//! The Tauri side of a loopback daemon or resident engine, split out of `rightkit-tauri-shell`.

pub mod b64;
pub mod command_policy;
#[cfg(feature = "companion")]
pub mod companion_tie;
#[cfg(feature = "daemon-host")]
pub mod daemon_env;
#[cfg(all(feature = "license", feature = "daemon-host"))]
pub mod daemon_license;
pub mod daemon_rpc;
#[cfg(feature = "daemon-stream")]
pub mod daemon_stream;
#[cfg(feature = "resident-attach")]
pub mod resident_attach;
