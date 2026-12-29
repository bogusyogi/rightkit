// the host app sandbox request shape: a thin adapter over `rightkit-sandbox`.
//
// The OS backends are RightKit's, except one piece:
// - **Linux** - seccomp-BPF (strict allowlist, network-only filter, architecture check) is
//   `rightkit_sandbox::confine_command`. Landlock stays local (`landlock.rs`,
//   RIGHTKIT-SERIOUS: RightKit's always adds `/proc`, `/etc`, `/sys`, `/dev` as readable roots,
//   which exposes `/proc/<pid>/environ` of same-user processes to the confined child (report T-2).
// - **macOS** - Seatbelt (`rightkit_sandbox::seatbelt`): the write-only tiers wrap the
//   command with `sandbox-exec` (`ConfinementMode::WriteOnly`, see
//   `shell::macos_sandbox_wrap_for_tier`); vendor drivers run deny-default in process.
// - **Windows** - AppContainer plus a Job Object; see `windows_appcontainer.rs`.
//
// What stays here is the host app's own model: [`SandboxConfig`] (the tier-shaped request the
// launch paths build) and its mapping onto the backends. A configured Linux restriction
// fails the launch when Landlock or seccomp is unavailable; selected isolation never
// silently becomes an unsandboxed run.

pub use rightkit_agent_policy::SandboxTier;

#[cfg(windows)]
pub use imp::{
    profile_sweep, release_pinned_read_roots, release_workspace_profile, set_profile_sweep,
    sweep_unused_profiles, AppContainerProfile, ConfinedProcess,
};

#[cfg(windows)]
pub use async_adapter::{
    spawn_confined_piped, spawn_confined_piped_with_env, AsyncOutput, AsyncStdin,
    ConfinedPipedChild,
};

#[cfg(windows)]
pub(crate) use async_adapter::resolve_program;
#[cfg(target_os = "linux")]
use super::landlock;
mod config;
#[allow(unused_imports)]
pub use config::*;
mod windows_appcontainer;
#[allow(unused_imports)]
pub use windows_appcontainer::*;
// RIGHTKIT-SERIOUS: the `RIGHTKIT_SANDBOX_READ_ROOTS` env channel feeds the local AppContainer backend's `PinnedTable` (report T-3). The breadth and interpreter checks (`read_root_is_too_broad`) are RightKit's.
// `shell_job()` is a thin adapter over `rightkit_child_process::WindowsJob`.
#[cfg(windows)]
pub use rightkit_child_process::WindowsJob;

/// Kill-on-close job with the host app's shell-child active-process cap.
#[cfg(windows)]
pub fn shell_job() -> std::io::Result<WindowsJob> {
    WindowsJob::new(Some(rightkit_child_process::DEFAULT_ACTIVE_PROCESS_LIMIT))
}

/// The default name of the reserved launch-environment key carrying extra read/execute roots for
/// one confined launch. The Windows AppContainer backend consumes (and removes) it
/// in `prepare_launch`, leasing each root read-only to the per-command
/// container SID for the lifetime of that command. Entries are separated by
/// [`SANDBOX_READ_ROOTS_SEPARATOR`] (`|` cannot appear in a Windows path).
/// Other backends ignore it. The key in force is [`sandbox_read_roots_env_name`], which follows
/// the host's environment prefix; this constant is that name under the default prefix.
pub const SANDBOX_READ_ROOTS_ENV: &str = "RIGHTKIT_SANDBOX_READ_ROOTS";

/// The launch-environment key that carries read/execute roots for this host:
/// `<prefix>_SANDBOX_READ_ROOTS` with the prefix of `rightkit_agent_config::set_env_prefix`
/// (`RIGHTKIT_SANDBOX_READ_ROOTS` by default, [`SANDBOX_READ_ROOTS_ENV`]).
pub fn sandbox_read_roots_env_name() -> String {
    rightkit_agent_config::env_name("SANDBOX_READ_ROOTS")
}

/// Separator between roots in [`SANDBOX_READ_ROOTS_ENV`].
pub const SANDBOX_READ_ROOTS_SEPARATOR: char = '|';

/// Build the launch-env entries that request read/execute access to `roots`.
/// Empty input yields no entry, so a launch without roots is unchanged.
pub fn sandbox_read_roots_env(roots: &[std::path::PathBuf]) -> Vec<(String, String)> {
    let joined = roots
        .iter()
        .map(|root| root.to_string_lossy().into_owned())
        .filter(|root| !root.is_empty())
        .collect::<Vec<_>>()
        .join(&SANDBOX_READ_ROOTS_SEPARATOR.to_string());
    if joined.is_empty() {
        Vec::new()
    } else {
        vec![(sandbox_read_roots_env_name(), joined)]
    }
}

/// Read the requested read/execute roots out of a launch environment.
///
/// The key can arrive through any launch env (e.g. a configured MCP server's
/// `env`), so a root is honoured only when it is an interpreter install
/// directory, the one purpose this channel exists for. Anything else is
/// dropped, so the key cannot open arbitrary directories to a confined child.
pub fn parse_sandbox_read_roots(env: &[(String, String)]) -> Vec<std::path::PathBuf> {
    let name = sandbox_read_roots_env_name();
    env.iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(&name))
        .flat_map(|(_, value)| value.split(SANDBOX_READ_ROOTS_SEPARATOR))
        .filter(|root| !root.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|root| is_interpreter_install_dir(root))
        .collect()
}

/// True when `dir` directly holds a Python interpreter executable. Deliberately narrower
/// than `rightkit_sandbox::is_interpreter_dir` (17 interpreters, also `bin`/`Scripts`):
/// this channel only exists to lease Python install roots.
pub fn is_interpreter_install_dir(dir: &std::path::Path) -> bool {
    const INTERPRETERS: &[&str] = &["python.exe", "python3.exe", "python", "python3"];
    INTERPRETERS.iter().any(|name| dir.join(name).is_file())
}

/// True when `root` is, or contains, a per-user directory, the user profile or a protected
/// secret folder (RightKit's check; stricter than the previous local one).
pub use rightkit_sandbox::read_root_is_too_broad;

/// The process-wide RightKit sandbox that owns the pinned read roots. Unlimited because a host
/// that admits every launch through `process_resource_authority` before it reaches the sandbox
/// needs no second cap, and the Practical profile would cap confined children at 4.
fn process_sandbox() -> &'static rightkit_sandbox::Sandbox {
    static SANDBOX: std::sync::OnceLock<rightkit_sandbox::Sandbox> = std::sync::OnceLock::new();
    SANDBOX.get_or_init(|| {
        rightkit_sandbox::Sandbox::new(rightkit_sandbox::ResourceAuthority::unlimited())
    })
}

/// Pin interpreter install directories as read/execute roots for the children confined through
/// `rightkit-sandbox` in this process. RightKit refuses a root that is too broad or not an
/// interpreter directory, and shares one pin per root. The caller holds the returned handle for as
/// long as the roots must stay readable; dropping the last handle on a root removes its pin.
///
/// On Windows these pins reach the `rightkit-sandbox` AppContainer backend only, not this crate's
/// own AppContainer launches, which take their extra roots from [`sandbox_read_roots_env`].
pub fn pin_interpreter_read_roots(
    roots: &[std::path::PathBuf],
) -> std::io::Result<rightkit_sandbox::PinHandle> {
    process_sandbox()
        .pin_read_roots(roots)
        .map_err(|error| std::io::Error::other(error.to_string()))
}

#[cfg(test)]
mod read_roots_env_tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn read_roots_round_trip_and_empty_is_no_entry() {
        assert!(sandbox_read_roots_env(&[]).is_empty());
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("Python311");
        let base = dir.path().join("Base");
        for root in [&install, &base] {
            std::fs::create_dir_all(root).unwrap();
            std::fs::write(root.join("python.exe"), b"x").unwrap();
        }
        let roots = vec![install, base];
        let env = sandbox_read_roots_env(&roots);
        assert_eq!(env.len(), 1);
        assert_eq!(parse_sandbox_read_roots(&env), roots);
    }

    #[test]
    fn read_roots_without_an_interpreter_are_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = dir.path().join("not-python");
        std::fs::create_dir_all(&secrets).unwrap();
        let env = sandbox_read_roots_env(&[secrets, PathBuf::from("C:/")]);
        assert!(parse_sandbox_read_roots(&env).is_empty());
    }
}
