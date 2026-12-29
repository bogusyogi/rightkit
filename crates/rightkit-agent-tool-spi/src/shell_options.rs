//! Host options that the sandbox and the shell model read; `shell` re-exports them.


host_option!(
    /// Linux: confines the shell, the native launch adapter and the streamed PTY through one
    /// `rightkit_sandbox::SandboxPolicy` built by `SandboxConfig::rightkit_policy`: Landlock grants
    /// only the listed paths (no implicit `/proc`, `/etc`, `/sys` or `/dev` root), the Landlock signal
    /// scope is the child's own domain, and the network is denied by seccomp. `false` (the default)
    /// keeps the crate's own Landlock ruleset (`SandboxConfig::seccomp_policy` for the seccomp half),
    /// which has no signal scope. Other platforms are unaffected.
    SANDBOX_POLICY_CONFINEMENT,
    set_sandbox_policy_confinement,
    sandbox_policy_confinement
);

host_option!(
    /// macOS: the Seatbelt profile for a vendor driver (`SandboxConfig::driver`) allows no write or
    /// ioctl on terminal devices and reads metadata only on the granted roots and their ancestors,
    /// and lists the certificate store (`/private/etc/ssl`) for reading in place of the blanket
    /// `/etc` read (rightkit#711). `false` (the default) keeps the wider profile.
    SANDBOX_STRICT_DRIVER_PROFILE,
    set_sandbox_strict_driver_profile,
    sandbox_strict_driver_profile
);

host_option!(
    /// Counts an acknowledged input sequence of a managed process as `sequence + 1` (the number of
    /// inputs acknowledged), so `last_acked_input_sequence` equals `next_input_sequence` once
    /// every input was delivered and a delivered write leaves no unacknowledged range; a re-attach
    /// is then no longer refused after the first input. `false` (the default) records the sequence
    /// number itself, which leaves the most recent delivered input looking unacknowledged.
    PROCESS_LEASE_ACK_COUNTS,
    set_process_lease_ack_counts,
    process_lease_ack_counts
);

pub static SHELL_NOTICE_LABEL: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Names the host in the bracketed notices the options above add to a result, for example
/// `[label: the command exited but ...]`. The default is `rightkit`. Call once at start-up;
/// returns `false` (and changes nothing) when a choice was already made.
pub fn set_shell_notice_label(label: &str) -> bool {
    SHELL_NOTICE_LABEL.set(label.to_string()).is_ok()
}

/// The label set by [`set_shell_notice_label`].
pub fn shell_notice_label() -> &'static str {
    SHELL_NOTICE_LABEL
        .get()
        .map(String::as_str)
        .unwrap_or("rightkit")
}
