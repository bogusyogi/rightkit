//! The whole provider program: command-line parsing, registration calls, the COM server and exit codes
//! (0 done, 1 refused or failed, 2 usage, 3 not supported by this Windows build). When the first argument is
//! `-PluginActivated`, the COM server starts regardless of trailing OS arguments (such as `-Embedding`), ignores
//! output flags, and never shows a dialog. The binary is a GUI-subsystem program, so interactive registration/status
//! runs report in a message box; passing `--quiet` or `--json` switches to non-interactive reporting over
//! stdout/stderr (attaching to the parent console when stdio is not redirected) without blocking on `MessageBoxW`.
//! Trailing unknown arguments on registration/status commands (or `-PluginActivated` after the first argument) are
//! rejected with exit code 2. The app passes its names, its engine and every word.

#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::io::Write;
use std::process::ExitCode;

use super::ffi::{attach_parent_console, build_floor_diagnostic, show_notice};
use super::register::{register, status, unregister};
use super::server::{serve, ServerOptions};
use crate::plugin::engine::{Engine, EngineFailure};
use crate::plugin::host::{
    BuildFloorDiagnostic, PluginState, ProviderCommand, ProviderInvocation, ProviderOutput,
    ProviderReport, RegisterError,
};

const EXIT_OK: u8 = 0;
const EXIT_FAILED: u8 = 1;

/// What one app's provider program is.
pub struct Provider<'a> {
    /// The class id and how the server runs.
    pub server: ServerOptions,
    /// The name shown in Settings and in the passkey chooser.
    pub display_name: &'a str,
    /// The connection to the signing service, made only when the OS activates the server.
    pub engine: &'a dyn Fn() -> Result<Box<dyn Engine>, EngineFailure>,
    /// The title of every message box.
    pub title: &'a str,
    /// What to say when registering, removing or reading the plugin failed.
    pub failed: &'a dyn Fn(RegisterError) -> String,
    /// What to say about whether the person switched the provider on.
    pub state: &'a dyn Fn(PluginState) -> String,
    /// What to say once the registration is removed.
    pub unregistered: &'a str,
    /// What to say for an argument it does not know.
    pub usage: &'a str,
}

struct Ops<'a> {
    activate: &'a dyn Fn() -> u8,
    register: &'a dyn Fn() -> Result<usize, RegisterError>,
    unregister: &'a dyn Fn() -> Result<(), RegisterError>,
    status: &'a dyn Fn() -> Result<PluginState, RegisterError>,
    diagnostic: &'a dyn Fn() -> Option<BuildFloorDiagnostic>,
}

fn failure_report(
    provider: &Provider<'_>,
    error: RegisterError,
    diagnostic: &dyn Fn() -> Option<BuildFloorDiagnostic>,
) -> ProviderReport {
    let diag = if matches!(error, RegisterError::Unsupported) {
        diagnostic()
    } else {
        None
    };
    ProviderReport::Failed {
        error,
        message: (provider.failed)(error),
        diagnostic: diag,
    }
}

fn status_report(provider: &Provider<'_>, ops: &Ops<'_>) -> ProviderReport {
    match (ops.status)() {
        Ok(state) => ProviderReport::State {
            state,
            message: (provider.state)(state),
        },
        Err(error) => failure_report(provider, error, ops.diagnostic),
    }
}

fn emit_report_to<W1: Write, W2: Write>(
    output: ProviderOutput,
    report: &ProviderReport,
    mut dialog: impl FnMut(&str, bool),
    mut stdout: W1,
    mut stderr: W2,
) {
    match output {
        ProviderOutput::Dialog => {
            dialog(&report.text(), report.is_error());
        }
        ProviderOutput::Quiet => {
            if report.is_error() {
                let _ = writeln!(stderr, "{}", report.text());
            } else {
                let _ = writeln!(stdout, "{}", report.text());
            }
        }
        ProviderOutput::Json => {
            let _ = writeln!(stdout, "{}", report.to_json_line());
        }
    }
}

fn emit_report(provider: &Provider<'_>, output: ProviderOutput, report: &ProviderReport) {
    if matches!(output, ProviderOutput::Quiet | ProviderOutput::Json) {
        attach_parent_console();
    }
    emit_report_to(
        output,
        report,
        |text, is_error| show_notice(provider.title, text, is_error),
        std::io::stdout(),
        std::io::stderr(),
    );
}

/// Runs the COM server to its idle exit.
fn activated(provider: &Provider<'_>) -> u8 {
    match (provider.engine)() {
        Ok(engine) => match serve(&provider.server, engine) {
            Ok(()) => EXIT_OK,
            Err(_) => EXIT_FAILED,
        },
        Err(_) => EXIT_FAILED,
    }
}

fn run_with(
    provider: &Provider<'_>,
    args: impl IntoIterator<Item = OsString>,
    ops: &Ops<'_>,
    emit: impl FnOnce(ProviderOutput, &ProviderReport),
) -> u8 {
    let raw: Vec<OsString> = args.into_iter().collect();
    // Non-Unicode words cannot match any command or flag; map to a sentinel rejected by the parser.
    let invocation = ProviderInvocation::parse(raw.iter().map(|arg| arg.to_str().unwrap_or("\0")));
    let report = match invocation.command {
        ProviderCommand::Activate => return (ops.activate)(),
        ProviderCommand::Register => match (ops.register)() {
            Ok(_) => status_report(provider, ops),
            Err(error) => failure_report(provider, error, ops.diagnostic),
        },
        ProviderCommand::Unregister => match (ops.unregister)() {
            Ok(()) => ProviderReport::Unregistered {
                message: provider.unregistered.to_string(),
            },
            Err(error) => failure_report(provider, error, ops.diagnostic),
        },
        ProviderCommand::Status => status_report(provider, ops),
        ProviderCommand::Unknown => ProviderReport::Usage {
            message: provider.usage.to_string(),
        },
    };
    emit(invocation.output, &report);
    report.exit_code()
}

/// Executes the provider command described by `args` (the arguments after the program name).
///
/// When the first argument is `-PluginActivated`, runs the COM server without showing any dialog regardless of
/// trailing OS arguments (such as `-Embedding`). Registration and status commands support `--quiet` and `--json`
/// non-interactive output and reject trailing unknown arguments with exit code 2.
pub fn run_provider(provider: &Provider<'_>, args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let ops = Ops {
        activate: &|| activated(provider),
        register: &|| register(provider.server.clsid, provider.display_name),
        unregister: &|| unregister(provider.server.clsid),
        status: &|| status(provider.server.clsid),
        diagnostic: &build_floor_diagnostic,
    };
    let code = run_with(provider, args, &ops, |output, report| {
        emit_report(provider, output, report);
    });
    ExitCode::from(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::time::Duration;

    use serde_json::json;

    use crate::plugin::engine::Methods;
    use crate::plugin::host::{diagnose_missing_exports, WindowsBuild, MIN_WINDOWS_BUILD_TEXT};
    use crate::plugin::response::ResponseFraming;

    fn test_provider<'a>(
        engine: &'a dyn Fn() -> Result<Box<dyn Engine>, EngineFailure>,
        failed: &'a dyn Fn(RegisterError) -> String,
        state: &'a dyn Fn(PluginState) -> String,
    ) -> Provider<'a> {
        Provider {
            server: ServerOptions {
                clsid: 1,
                idle_exit: Duration::from_secs(60),
                methods: Methods::VAULT,
                framing: ResponseFraming::Bare,
            },
            display_name: "Test",
            engine,
            title: "Test provider",
            failed,
            state,
            unregistered: "unregistered",
            usage: "usage",
        }
    }

    fn os_args(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn quiet_and_json_modes_report_without_modal_dialog() {
        let engine = || Err(EngineFailure::Unavailable);
        let failed = |err: RegisterError| format!("failed:{err:?}");
        let state = |st: PluginState| format!("state:{st:?}");
        let provider = test_provider(&engine, &failed, &state);

        let ops = Ops {
            activate: &|| EXIT_OK,
            register: &|| Ok(64),
            unregister: &|| Ok(()),
            status: &|| Ok(PluginState::Enabled),
            diagnostic: &|| None,
        };

        let quiet_cases: &[&[&str]] = &[
            &["--register", "--quiet"],
            &["--unregister", "--quiet"],
            &["--status", "--quiet"],
        ];
        for args in quiet_cases {
            let mut dialogs = 0usize;
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let code = run_with(&provider, os_args(args), &ops, |output, report| {
                emit_report_to(
                    output,
                    report,
                    |_, _| dialogs += 1,
                    &mut stdout,
                    &mut stderr,
                );
            });
            assert_eq!(code, 0);
            assert_eq!(dialogs, 0);
            assert!(!stdout.is_empty());
            assert!(stderr.is_empty());
        }

        let mut dialogs = 0usize;
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = run_with(
            &provider,
            os_args(&["--status", "--json"]),
            &ops,
            |output, report| {
                emit_report_to(
                    output,
                    report,
                    |_, _| dialogs += 1,
                    &mut stdout,
                    &mut stderr,
                );
            },
        );
        assert_eq!(code, 0);
        assert_eq!(dialogs, 0);
        assert!(stderr.is_empty());
        let parsed: serde_json::Value = serde_json::from_slice(&stdout).unwrap_or_default();
        assert_eq!(parsed.get("ok"), Some(&json!(true)));
        assert_eq!(parsed.get("state"), Some(&json!("enabled")));
    }

    #[test]
    fn trailing_unknown_args_are_rejected_without_running_commands() {
        let engine = || Err(EngineFailure::Unavailable);
        let failed = |err: RegisterError| format!("failed:{err:?}");
        let state = |st: PluginState| format!("state:{st:?}");
        let provider = test_provider(&engine, &failed, &state);

        let called = Cell::new(0usize);
        let ops = Ops {
            activate: &|| {
                called.set(called.get() + 1);
                EXIT_OK
            },
            register: &|| {
                called.set(called.get() + 1);
                Ok(64)
            },
            unregister: &|| {
                called.set(called.get() + 1);
                Ok(())
            },
            status: &|| {
                called.set(called.get() + 1);
                Ok(PluginState::Disabled)
            },
            diagnostic: &|| None,
        };

        let trailing_cases: &[(&[&str], bool)] = &[
            (&["--status", "extra"], true),
            (&["--register", "--extra"], true),
            (&["--unregister", "extra"], true),
            (&["--status", "-PluginActivated"], true),
            (&["--quiet", "-PluginActivated"], false),
            (&["--status", "--quiet", "extra"], false),
            (&["--register", "--json", "extra"], false),
        ];
        for (args, expect_dialog) in trailing_cases {
            let mut dialogs = 0usize;
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let code = run_with(&provider, os_args(args), &ops, |output, report| {
                emit_report_to(
                    output,
                    report,
                    |_, _| dialogs += 1,
                    &mut stdout,
                    &mut stderr,
                );
            });
            assert_eq!(code, 2);
            assert_eq!(dialogs, usize::from(*expect_dialog));
        }
        assert_eq!(called.get(), 0);
    }

    #[test]
    fn plugin_activated_accepts_com_trailing_args_without_dialog() {
        let engine = || Err(EngineFailure::Unavailable);
        let failed = |err: RegisterError| format!("failed:{err:?}");
        let state = |st: PluginState| format!("state:{st:?}");
        let provider = test_provider(&engine, &failed, &state);

        let activated_calls = Cell::new(0usize);
        let other_calls = Cell::new(0usize);
        let ops = Ops {
            activate: &|| {
                activated_calls.set(activated_calls.get() + 1);
                EXIT_OK
            },
            register: &|| {
                other_calls.set(other_calls.get() + 1);
                Ok(64)
            },
            unregister: &|| {
                other_calls.set(other_calls.get() + 1);
                Ok(())
            },
            status: &|| {
                other_calls.set(other_calls.get() + 1);
                Ok(PluginState::Disabled)
            },
            diagnostic: &|| None,
        };

        let activation_cases: &[&[&str]] = &[
            &["-PluginActivated"],
            &["-PluginActivated", "-Embedding"],
            &["-PluginActivated", "extra"],
            &["-PluginActivated", "--quiet"],
            &["-PluginActivated", "--json"],
        ];
        for args in activation_cases {
            let mut emitted = 0usize;
            let code = run_with(&provider, os_args(args), &ops, |_, _| {
                emitted += 1;
            });
            assert_eq!(code, EXIT_OK);
            assert_eq!(emitted, 0);
        }
        assert_eq!(activated_calls.get(), activation_cases.len());
        assert_eq!(other_calls.get(), 0);
    }

    #[test]
    fn unsupported_error_includes_build_floor_diagnostic_in_quiet_and_json() {
        let engine = || Err(EngineFailure::Unavailable);
        let failed = |_: RegisterError| "unsupported os".to_string();
        let state = |_: PluginState| String::new();
        let provider = test_provider(&engine, &failed, &state);

        let ops = Ops {
            activate: &|| EXIT_OK,
            register: &|| Err(RegisterError::Unsupported),
            unregister: &|| Err(RegisterError::Unsupported),
            status: &|| Err(RegisterError::Unsupported),
            diagnostic: &|| {
                Some(diagnose_missing_exports(Some(WindowsBuild::new(
                    10, 0, 26100, 6724,
                ))))
            },
        };

        let mut stderr = Vec::new();
        let mut stdout = Vec::new();
        let code = run_with(
            &provider,
            os_args(&["--status", "--quiet"]),
            &ops,
            |output, report| {
                emit_report_to(output, report, |_, _| {}, &mut stdout, &mut stderr);
            },
        );
        assert_eq!(code, 3);
        assert!(stdout.is_empty());
        let err_text = String::from_utf8_lossy(&stderr);
        assert!(err_text.contains(MIN_WINDOWS_BUILD_TEXT));
        assert!(err_text.contains("10.0.26100.6724"));

        let mut json_out = Vec::new();
        let mut json_err = Vec::new();
        let code = run_with(
            &provider,
            os_args(&["--status", "--json"]),
            &ops,
            |output, report| {
                emit_report_to(output, report, |_, _| {}, &mut json_out, &mut json_err);
            },
        );
        assert_eq!(code, 3);
        assert!(json_err.is_empty());
        let parsed: serde_json::Value = serde_json::from_slice(&json_out).unwrap_or_default();
        assert_eq!(parsed.get("ok"), Some(&json!(false)));
        assert_eq!(parsed.get("exit_code"), Some(&json!(3)));
        assert_eq!(
            parsed.get("min_windows_build"),
            Some(&json!(MIN_WINDOWS_BUILD_TEXT))
        );
        assert_eq!(
            parsed.get("detected_windows_build"),
            Some(&json!("10.0.26100.6724"))
        );
    }
}
