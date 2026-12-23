//! Engine-split Move 6 (docs/plans/ENGINE-SPLIT.md, section C): the
//! core process and the IPC transport that carries the engine
//! method table over a `rightkit-daemon` service. Since Move 9 the process
//! engine is the only engine the shell has: it opens no database, and `InProcess` stays as the
//! transport the core itself and the tests use.
//!
//! Trust boundary. The service is the UI service, private to one launch: the
//! shell creates a private suite root, starts the core as an owned child
//! (`rightkit-child-process`), and hands it a per-launch session secret over
//! stdin, never argv or the environment. The hello and every request carry that secret and
//! the host library compares it in constant time (`ServiceConfig::private_secret`) before any
//! handler runs, so a
//! same-user process that can open the pipe and claim the shell's app label
//! still cannot unlock the database, approve anything or read mail. The app
//! label is only an allowlist key. The shell connects with
//! `Client::connect_expecting` and sends the secret only after the OS has
//! shown that the listener is the core process binary beside it. The core in turn serves only
//! the shell binary beside itself (team-signed on macOS, when the core is) and derives that
//! from its own location, never from what the launcher sends.
//!
//! Nothing here names a window-toolkit type; `shell_mode` wires the transport for the shell.

pub(crate) mod agent_host;
pub(crate) mod client;
pub(crate) mod core_main;
pub(crate) mod host;
pub(crate) mod policy;
pub(crate) mod shell_mode;
pub(crate) mod spawn;
pub(crate) mod supervise;
pub(crate) mod wire;

/// The core's entry point (`core/src/main.rs`). Returns the process exit code.
pub fn core_main(config: crate::host::MailHostConfig) -> i32 {
    core_main::run(config)
}

/// The one long call: events stream until the shell hangs up.
pub const SUBSCRIBE: &str = "ui.subscribe";
/// Ends the core cleanly (the shell sends it at quit).
pub const SHUTDOWN: &str = "ui.shutdown";
/// The most JSON text one call or answer may carry. A frame stays at `rightkit-daemon`'s 16 MiB;
/// a larger message travels as several (chunked calls, rightkit#294: `Client::call_large` on the
/// shell side) and the core assembles it under this second bound, set on the host
/// (`HostOptions::max_message`) so a peer that holds no session secret cannot make the core
/// buffer the daemon's 256 MiB default before the secret check. A caller whose message could
/// exceed it refuses in plain words first (file hand-over, attachment preview, raw message source).
pub const MAX_PAYLOAD_BYTES: usize = 64 * 1024 * 1024;

/// Error codes this transport adds on the wire. `unauthenticated` is
/// `rightkit_daemon::ERROR_UNAUTHENTICATED`.
pub const ERR_UNKNOWN_METHOD: &str = "engine_unknown_method";
pub const ERR_BAD_PARAMS: &str = "engine_bad_params";
pub const ERR_FAILED: &str = "engine_failed";

#[cfg(test)]
mod rig_tests;
