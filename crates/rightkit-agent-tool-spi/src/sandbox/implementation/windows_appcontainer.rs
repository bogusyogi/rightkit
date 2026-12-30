use super::*;

// RIGHTKIT-SERIOUS: the Windows AppContainer backend stays local (report T-3; form in docs/rightkit-exceptions/outside-M-rows.md,
// re-checked against rightkit-sandbox 0.6.1). 0.6.1 `Sandbox::spawn_pty` returns `SandboxError::Unsupported("sandboxed PTY is
// implemented for macOS only")` off macOS (spawn.rs), and `AppContainerProfile` exposes no raw CreateProcessW with a caller
// attribute list, so `managed_pty_windows.rs` cannot be confined through RightKit. The profile, lease and pinned-root
// registries here serve that path, so the async piped spawn built on them stays with it. No DENY ACE is written here: it is
// inert against a lowbox token (RightKit #887), so a grant that contains a protected secret is refused instead.
// ---------------------------------------------------------------------------
// Windows AppContainer — the confinement boundary drivers previously lacked
// ---------------------------------------------------------------------------
//
// A Job Object bounds how much a process may consume (process count, kill on
// close). It does not bound what a process may reach: under a Job Object alone a
// driver reads and writes anything the user can. Linux gets Landlock, macOS gets
// Seatbelt, and Windows got nothing comparable until this module.
//
// The boundary here is an AppContainer (lowbox token), which is deny-by-default
// for files and registry. Access is granted by ACLing specific directories to
// the container SID, and network is granted by capability rather than filtered
// after the fact — withholding `internetClient` means no egress at all.
//
// Unlike macOS, Windows has no in-process equivalent of `sandbox_init`: an
// AppContainer can only be established at process creation, via a
// `SECURITY_CAPABILITIES` entry in a `STARTUPINFOEX` attribute list. That is why
// this path uses `CreateProcessW` directly rather than `std::process::Command`,
// which cannot pass process-thread attributes.
//
// The Job Object remains in use alongside this; the two are complementary.

mod async_adapter;
mod imp;

pub use async_adapter::{
    resolve_program, spawn_confined_piped, spawn_confined_piped_with_env, AsyncOutput, AsyncStdin,
    ConfinedPipedChild,
};
pub use imp::{
    profile_sweep, release_pinned_read_roots, release_workspace_profile, set_profile_sweep,
    sweep_unused_profiles, AppContainerProfile, ConfinedProcess,
};
