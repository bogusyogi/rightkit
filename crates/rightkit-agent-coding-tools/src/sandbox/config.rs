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

/// Configuration for process sandboxing.
#[derive(Debug, Clone)]
pub struct SandboxConfig {
    /// Filesystem paths the sandboxed process may read from. Reading does not grant execution.
    /// If every path list is empty, no Landlock path restriction is applied.
    pub allowed_read_paths: Vec<std::path::PathBuf>,
    /// Filesystem paths the sandboxed process may read and execute from.
    pub allowed_exec_paths: Vec<std::path::PathBuf>,
    /// Filesystem paths the sandboxed process may write to.
    pub allowed_write_paths: Vec<std::path::PathBuf>,
    /// Existing paths beneath an allowed root that the Linux Landlock ruleset must not make
    /// readable. Ignored by other backends.
    pub withheld_read_paths: Vec<std::path::PathBuf>,
    /// Whether to apply the strict seccomp allowlist (Linux). The allowlist omits
    /// the network syscalls, so it also denies egress.
    pub seccomp_enabled: bool,
    /// Whether to deny outbound network. Without `seccomp_enabled` this is the
    /// network-only seccomp filter on Linux.
    pub network_denied: bool,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            allowed_read_paths: Vec::new(),
            allowed_exec_paths: Vec::new(),
            allowed_write_paths: Vec::new(),
            withheld_read_paths: Vec::new(),
            seccomp_enabled: false, // off by default; enabled by the `strict` tier
            network_denied: false,
        }
    }
}

impl SandboxConfig {
    pub fn new() -> Self {
        Self::default()
    }

    /// Allow reading from the given path (and all files under it if it's a directory).
    pub fn allow_read(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.allowed_read_paths.push(path.into());
        self
    }

    /// Whether no read, exec or write path is listed (a network-only request).
    fn lists_no_path(&self) -> bool {
        self.allowed_read_paths.is_empty()
            && self.allowed_exec_paths.is_empty()
            && self.allowed_write_paths.is_empty()
    }

    /// Allow reading and executing from the given path (and all files under it).
    pub fn allow_exec(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.allowed_exec_paths.push(path.into());
        self
    }

    /// Allow writing to the given path.
    pub fn allow_write(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.allowed_write_paths.push(path.into());
        self
    }

    /// Withhold reading `path` (see [`SandboxConfig::withheld_read_paths`]).
    pub fn withhold_read(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.withheld_read_paths.push(path.into());
        self
    }

    /// Enable seccomp syscall filtering.
    pub fn with_seccomp(mut self) -> Self {
        self.seccomp_enabled = true;
        self
    }

    /// Deny outbound network (see [`SandboxConfig::network_denied`]).
    pub fn deny_network(mut self) -> Self {
        self.network_denied = true;
        self
    }

    /// The RightKit policy for the seccomp half of this request (Linux): network denied with
    /// the strict allowlist (`seccomp_enabled`) or the network-only filter (`network_denied`).
    /// It lists no path and skips Landlock, so only the seccomp program is applied; the
    /// filesystem half is `sandbox::landlock` (see the RIGHTKIT-SERIOUS note there). `None` when
    /// the request does not deny the network.
    pub fn seccomp_policy(&self) -> Option<rightkit_sandbox::SandboxPolicy> {
        if !(self.seccomp_enabled || self.network_denied) {
            return None;
        }
        Some(
            rightkit_sandbox::SandboxPolicy::new()
                .network(rightkit_sandbox::NetworkPolicy::Deny)
                .seccomp(if self.seccomp_enabled {
                    rightkit_sandbox::SeccompMode::Allowlist
                } else {
                    rightkit_sandbox::SeccompMode::NetworkOnly
                })
                .landlock(rightkit_sandbox::LandlockMode::SkipWhenNoPaths),
        )
    }

    /// The RightKit policy for this whole request (any platform; used by `SandboxConfig::confine`
    /// on Linux with `shell::set_sandbox_policy_confinement` and by the streamed PTY in
    /// `managed_pty.rs`). Landlock grants ONLY the listed paths (`SystemRoots::None`),
    /// `withheld_read_paths` become `deny_read`, the Landlock signal scope is `Own`, and the
    /// network is denied with the strict allowlist (`seccomp_enabled`) or the network-only filter
    /// (`network_denied`). With no path in either list only the seccomp half applies. A relative
    /// path is refused rather than resolved against the child's working directory.
    pub fn rightkit_policy(&self) -> Result<rightkit_sandbox::SandboxPolicy, std::io::Error> {
        if let Some(path) = self
            .allowed_read_paths
            .iter()
            .chain(&self.allowed_exec_paths)
            .chain(&self.allowed_write_paths)
            .find(|path| !path.is_absolute())
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("sandbox path must be absolute: {}", path.display()),
            ));
        }
        let mut policy = rightkit_sandbox::SandboxPolicy::new()
            .system_roots(rightkit_sandbox::SystemRoots::None);
        for path in &self.allowed_read_paths {
            policy = policy.allow_read(path);
        }
        for path in &self.allowed_exec_paths {
            policy = policy.allow_exec(path);
        }
        for path in &self.allowed_write_paths {
            policy = policy.allow_write(path);
        }
        for path in &self.withheld_read_paths {
            policy = policy.deny_read(path);
        }
        let wants_network_filter = self.network_denied || self.seccomp_enabled;
        if wants_network_filter {
            policy = policy
                .network(rightkit_sandbox::NetworkPolicy::Deny)
                .seccomp(if self.seccomp_enabled {
                    rightkit_sandbox::SeccompMode::Allowlist
                } else {
                    rightkit_sandbox::SeccompMode::NetworkOnly
                });
        } else {
            // `SandboxPolicy` denies the network by default (with the strict seccomp allowlist),
            // so a request that keeps the network must say so: without this every Workspace-Write
            // launch through the RightKit policy lost the network it was promised.
            policy = policy.network(rightkit_sandbox::NetworkPolicy::Allow);
        }
        if self.lists_no_path() {
            policy = policy.landlock(rightkit_sandbox::LandlockMode::SkipWhenNoPaths);
            if wants_network_filter {
                policy = policy.signal_scope(rightkit_sandbox::SignalScope::Own);
            }
        } else {
            policy = policy.signal_scope(rightkit_sandbox::SignalScope::Own);
        }
        Ok(policy)
    }

    /// Confine `command` (Linux) to this request: Landlock for the listed paths (local, see
    /// `sandbox::landlock`), then RightKit's seccomp program when the network is denied. Each
    /// is prepared in the parent and applied by a syscall-only `pre_exec` hook, in that order.
    /// With `shell::set_sandbox_policy_confinement` the whole request goes through one RightKit
    /// policy instead ([`SandboxConfig::rightkit_policy`]: Landlock for the listed paths, the
    /// signal scope and, when the network is denied, seccomp).
    /// Call it after any earlier `pre_exec` closure that needs the pre-confinement state.
    /// Fails closed: an error means the command must not run. A read path is read only, an exec
    /// path read plus execute, a write path everything; a relative path is refused rather than
    /// resolved against the child's working directory.
    #[cfg(target_os = "linux")]
    pub fn confine(&self, command: &mut std::process::Command) -> std::io::Result<()> {
        use std::os::unix::process::CommandExt as _;
        if crate::shell::sandbox_policy_confinement() {
            let policy = self.rightkit_policy()?;
            return rightkit_sandbox::confine_command(command, &policy);
        }
        if let Some(path) = self
            .allowed_read_paths
            .iter()
            .chain(&self.allowed_exec_paths)
            .chain(&self.allowed_write_paths)
            .find(|path| !path.is_absolute())
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("sandbox path must be absolute: {}", path.display()),
            ));
        }
        let landlock = super::landlock::PreparedLandlock::new(
            &self.allowed_read_paths,
            &self.allowed_exec_paths,
            &self.allowed_write_paths,
            &self.withheld_read_paths,
        )?;
        // SAFETY: `apply` performs only prctl and landlock_restrict_self on state prepared
        // above; nothing allocates in the child.
        unsafe {
            command.pre_exec(move || landlock.apply());
        }
        if let Some(policy) = self.seccomp_policy() {
            rightkit_sandbox::confine_command(command, &policy)?;
        }
        Ok(())
    }
}

/// Character devices a confined child may open for writing. Each is a device node, so a write grant
/// reaches no file. `/dev/tty` is deliberately absent: confined shells run in their own session
/// with no controlling terminal, and a terminal grant would let a child write escape sequences
/// to the operator's terminal.
#[cfg(target_os = "linux")]
pub(crate) const LINUX_WRITE_DEVICES: &[&str] = &["/dev/null", "/dev/zero", "/dev/full"];
#[cfg(target_os = "linux")]
pub(crate) const LINUX_READ_DEVICES: &[&str] = &["/dev/urandom", "/dev/random"];
/// System files a confined child may read. Specific files only: `/etc`, `/proc` and `/sys` stay closed.
#[cfg(target_os = "linux")]
pub(crate) const LINUX_SYSTEM_READ_FILES: &[&str] = &[
    "/etc/gitconfig",
    "/etc/alternatives",
    "/etc/ld.so.cache",
    "/etc/passwd",
    "/etc/group",
    "/etc/nsswitch.conf",
    "/etc/hosts",
    "/etc/resolv.conf",
    "/etc/localtime",
];
/// Confine a vendor-driver `command` to its `executable`, `cwd` and managed `home`.
/// Egress stays allowed: vendor CLIs talk to their own provider.
///
/// - Linux: Landlock reads `executable`, `cwd`, the system roots and the shell's device and
///   system files (name lookup, `/dev/null`); `home` and `/dev/null`-like devices are writable,
///   and `cwd` too when `cwd_writable`.
/// - macOS: deny-default Seatbelt, execute `executable`, read `cwd`, write `home` plus
///   temp. `exec_any` is deliberately NOT set: execution stays limited to the system
///   directories plus `executable` (the behaviour before this port); enabling it is a product
///   decision, see the wave-3 notes.
///
/// Registers a `pre_exec` hook after whatever the caller registered first (for example
/// `setpgid`). Fails closed.
#[cfg(unix)]
// RIGHTKIT-SERIOUS: RightKit's Strict Seatbelt profile allows ioctl and writes on /dev/ttys* and metadata reads everywhere, wider than the old driver profile (report T-4)
pub fn confine_driver_command(
    command: &mut std::process::Command,
    executable: &std::path::Path,
    cwd: &std::path::Path,
    cwd_writable: bool,
    home: &std::path::Path,
) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        // Seatbelt grants the working directory read-only on every driver launch.
        let _ = cwd_writable;
        let mut policy = rightkit_sandbox::SandboxPolicy::new()
            .allow_exec(executable)
            .allow_read(cwd)
            .allow_write(home)
            .network(rightkit_sandbox::NetworkPolicy::Allow);
        // With `shell::set_sandbox_strict_driver_profile`: a driver talks over pipes, never a
        // terminal, so no write or ioctl on terminal devices, and metadata only on the granted
        // roots and their ancestors (RightKit #711). The blanket /etc read goes with it, so the
        // certificate store is listed, as on Linux.
        if crate::shell::sandbox_strict_driver_profile() {
            policy = policy
                .allow_tty(false)
                .allow_global_metadata(false)
                .allow_read("/private/etc/ssl");
        }
        // The driver's MCP config launches the host app's own executable (the session gateway).
        if let Ok(own) = std::env::current_exe() {
            policy = policy.allow_exec(own);
        }
        // Compilers, test runners and CLIs need scratch space.
        for temp in ["/private/tmp", "/private/var/tmp", "/private/var/folders"] {
            policy = policy.allow_write(temp);
        }
        rightkit_sandbox::confine_command(command, &policy)
    }
    #[cfg(target_os = "linux")]
    {
        let mut config = SandboxConfig::new()
            .allow_exec(executable)
            .allow_read(cwd)
            .allow_read(home)
            .allow_write(home)
            .allow_exec("/usr")
            .allow_exec("/bin")
            .allow_exec("/lib")
            .allow_exec("/lib64")
            .allow_read("/etc/ssl");
        for device in LINUX_WRITE_DEVICES {
            config = config.allow_write(*device);
        }
        for file in LINUX_READ_DEVICES.iter().chain(LINUX_SYSTEM_READ_FILES) {
            config = config.allow_read(*file);
        }
        // The driver's MCP config launches the host app's own executable (the session gateway).
        if let Ok(own) = std::env::current_exe() {
            config = config.allow_exec(own);
        }
        if cwd_writable {
            config = config.allow_write(cwd);
        }
        config.confine(command)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (command, executable, cwd, cwd_writable, home);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "driver sandbox is implemented for Linux and macOS only; refusing an unsandboxed launch",
        ))
    }
}

#[cfg(test)]
mod config_tests {
    use super::*;
    use rightkit_sandbox::{LandlockMode, NetworkPolicy, SeccompMode};

    #[cfg(target_os = "linux")]
    #[test]
    fn a_confined_driver_can_open_dev_null_and_the_name_lookup_files() {
        let cwd = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let mut command = rightkit_child_process::command_std("/bin/sh");
        command
            .args(["-c", "cat /etc/hosts > /dev/null"])
            .current_dir(cwd.path());
        confine_driver_command(
            &mut command,
            std::path::Path::new("/bin/sh"),
            cwd.path(),
            false,
            home.path(),
        )
        .unwrap();
        assert!(command.status().unwrap().success());
    }

    #[test]
    fn deny_network_builder_sets_flag() {
        assert!(SandboxConfig::new().deny_network().network_denied);
        assert!(!SandboxConfig::new().network_denied);
    }

    #[test]
    fn strict_config_denies_network_with_the_allowlist() {
        let policy = SandboxConfig::new()
            .with_seccomp()
            .seccomp_policy()
            .unwrap();
        assert_eq!(policy.network, NetworkPolicy::Deny);
        assert_eq!(policy.seccomp, SeccompMode::Allowlist);
        // Seccomp only: the filesystem half is the local Landlock backend.
        assert_eq!(policy.landlock, LandlockMode::SkipWhenNoPaths);
        assert!(policy.read_paths.is_empty() && policy.write_paths.is_empty());
        assert!(policy.exec_paths.is_empty());
    }

    #[test]
    fn network_only_config_uses_the_network_only_filter() {
        let policy = SandboxConfig::new()
            .deny_network()
            .seccomp_policy()
            .unwrap();
        assert_eq!(policy.network, NetworkPolicy::Deny);
        assert_eq!(policy.seccomp, SeccompMode::NetworkOnly);
    }

    #[test]
    fn tier_parse_maps_known_and_unknown_values() {
        assert_eq!(SandboxTier::parse("none"), SandboxTier::Disabled);
        assert_eq!(SandboxTier::parse(" OFF "), SandboxTier::Disabled);
        assert_eq!(SandboxTier::parse("strict"), SandboxTier::Strict);
        assert_eq!(SandboxTier::parse("Strict"), SandboxTier::Strict);
        assert_eq!(SandboxTier::parse("landlock-seccomp"), SandboxTier::Strict);
        assert_eq!(SandboxTier::parse("landlock"), SandboxTier::WorkspaceWrite);
        // Empty / unknown input fails closed to the shared strict default.
        assert_eq!(SandboxTier::parse(""), SandboxTier::Strict);
        assert_eq!(
            SandboxTier::parse("workspace-write"),
            SandboxTier::WorkspaceWrite
        );
        assert_eq!(SandboxTier::parse("garbage"), SandboxTier::Strict);
        assert_eq!(SandboxTier::default(), SandboxTier::Strict);
    }
}
