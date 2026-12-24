//! [`console_tab::focus`](super::console_tab::focus) in a short-lived helper process of the
//! host's own executable: the launching side with its time limit, and the argument side.

use std::ffi::OsString;
use std::process::{ExitCode, Stdio};
use std::time::Duration;

use rightkit_child_process::{JobAssignmentMode, OwnedCommand};
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

use super::console_tab::{self, Outcome};

/// The host's names and limits for the helper.
pub struct Helper {
    /// The argument that turns a start of the executable into the helper.
    pub argument: &'static str,
    /// What the marked console title starts with.
    pub marker_prefix: &'static str,
    /// The thread that waits for the helper.
    pub thread_name: &'static str,
    /// How long the helper may run before its process tree is ended.
    pub run_bound: Duration,
    /// How long ending the tree may take.
    pub reap_bound: Duration,
}

pub struct HelperHooks {
    /// Whether the process with this id and start time is still alive.
    pub process_alive: fn(u32, u64) -> bool,
    pub info: fn(&str, &[(&str, &str)]),
    /// A failed Win32 call: operation, error, context.
    pub win32_error: fn(&str, &windows::core::Error, &str),
}

/// Starts the helper for the process `pid` that started at `started_ms`, lets it take the
/// foreground and reports how it ended.
pub fn request(helper: &'static Helper, hooks: &HelperHooks, pid: u32, started_ms: u64) {
    let info = hooks.info;
    let spawned = std::env::current_exe().and_then(|exe| {
        let mut command = rightkit_child_process::command_std(exe);
        command
            .arg(helper.argument)
            .arg(pid.to_string())
            .arg(started_ms.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut owned = OwnedCommand::from_command(command);
        owned.job_assignment_mode(JobAssignmentMode::BestEffort);
        owned.spawn()
    });
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            info(
                "terminal_focus_failed",
                &[("reason", error.to_string().as_str())],
            );
            return;
        }
    };
    // SAFETY: takes a process id only.
    if let Err(error) = unsafe { AllowSetForegroundWindow(child.id()) } {
        (hooks.win32_error)("AllowSetForegroundWindow", &error, "terminal_focus");
    }
    let waiter = std::thread::Builder::new()
        .name(helper.thread_name.into())
        .spawn(move || match child.wait_timeout(helper.run_bound) {
            Ok(Some(status)) => {
                let outcome = status
                    .code()
                    .and_then(console_tab::outcome_name)
                    .unwrap_or("helper_failed");
                info(
                    "terminal_focus",
                    &[("pid", pid.to_string().as_str()), ("outcome", outcome)],
                );
            }
            _ => {
                if let Err(error) = child.terminate_tree_bounded(helper.reap_bound) {
                    info(
                        "terminal_focus_reap_failed",
                        &[("reason", error.to_string().as_str())],
                    );
                }
            }
        });
    if let Err(error) = waiter {
        info(
            "terminal_focus_failed",
            &[("reason", error.to_string().as_str())],
        );
    }
}

/// When this process was started as the helper, focuses the terminal and returns the exit code
/// that names the outcome.
pub fn run_if_requested(helper: &Helper, hooks: &HelperHooks) -> Option<ExitCode> {
    let mut args = std::env::args_os().skip(1);
    if args.next()? != helper.argument {
        return None;
    }
    let number = |arg: Option<OsString>| arg?.to_str()?.parse::<u64>().ok();
    let pid = number(args.next()).and_then(|pid| u32::try_from(pid).ok());
    let outcome = match (pid, number(args.next())) {
        (Some(pid), Some(started_ms)) => console_tab::focus(
            pid,
            helper.marker_prefix,
            &console_tab::Hooks {
                session_alive: &|| (hooks.process_alive)(pid, started_ms),
                win32_error: &hooks.win32_error,
            },
        ),
        _ => Outcome::BadArguments,
    };
    Some(ExitCode::from(outcome as u8))
}
