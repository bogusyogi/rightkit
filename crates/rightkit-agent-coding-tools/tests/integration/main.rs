//! The integration tests, one binary.

#[cfg(all(feature = "host", any(target_os = "linux", target_os = "macos")))]
mod operator_process_dies_with_host;
mod path_deny;
#[cfg(all(unix, feature = "host"))]
mod process_input_destructive_guard;
#[cfg(all(
    feature = "host",
    any(windows, target_os = "linux", target_os = "macos")
))]
mod process_input_typed_pty;
#[cfg(all(
    feature = "host",
    any(windows, target_os = "linux", target_os = "macos")
))]
mod pty_child_env;
#[cfg(all(unix, feature = "host"))]
mod shell_exec_boundary;
#[cfg(all(feature = "host", target_os = "linux"))]
mod shell_withheld_secrets;
