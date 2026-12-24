//! The `apps` verb: the installed list, update check, one app's detail and uninstall.

use rightkit_app_cli::args::{CliFailure, require_empty};
use serde_json::{Value, json};

#[cfg(unix)]
use super::uninstall::{self, Uninstalled};
#[cfg(windows)]
use super::uninstall_windows::{self, Uninstalled};
#[cfg(unix)]
use crate::app_manager;
#[cfg(windows)]
use crate::apps_windows::{self, updates};

/// What the app supplies to the `apps` verb.
pub struct AppsCli<'a> {
    /// `--json` was given.
    pub machine: bool,
    /// Prints one line on stdout.
    pub print: &'a dyn Fn(&str),
    /// Prints an inspection answer.
    pub inspect: &'a dyn Fn(Value),
    /// The note on a Windows detail answer about where leftover folders are listed.
    #[cfg(windows)]
    pub detail_note: &'a str,
    /// Where the app offers leftover folders, as it reads after "in".
    #[cfg(windows)]
    pub leftovers: &'a str,
}

/// The path of an app named by path or bundle id.
#[cfg(unix)]
pub(super) fn resolve_app(target: &str) -> Result<String, String> {
    if target.contains('/') || target.ends_with(".app") {
        return Ok(rightkit_app_cli::paths::resolve_path(target)?
            .to_string_lossy()
            .into_owned());
    }
    app_manager::path_of_bundle_id(target)
}

#[cfg(windows)]
pub fn run(cli: &AppsCli<'_>, mut arguments: Vec<String>) -> Result<(), CliFailure> {
    if arguments.is_empty() {
        return Err("apps requires list, updates, detail or uninstall".into());
    }
    let sub = arguments.remove(0);
    match sub.as_str() {
        "list" => {
            require_empty(&arguments)?;
            let apps: Vec<_> = apps_windows::read_installed()?
                .into_iter()
                .map(|app| app.entry)
                .collect();
            (cli.inspect)(json!({"apps": apps}));
        }
        "updates" => {
            require_empty(&arguments)?;
            let installed = apps_windows::read_installed()?;
            let found = updates::check(&installed, &|_: &updates::AppUpdate| {})?;
            if cli.machine {
                (cli.print)(
                    &json!({"checked_at": found.checked_at, "apps": found.apps}).to_string(),
                );
            } else {
                for row in &found.apps {
                    (cli.print)(&format!(
                        "{}: update available {} (installed {}, via {})",
                        row.name,
                        row.latest_version.as_deref().unwrap_or("?"),
                        row.installed_version.as_deref().unwrap_or("?"),
                        row.source
                    ));
                }
                (cli.print)(&format!(
                    "{} update(s) available across {} apps",
                    found.apps.len(),
                    installed.len()
                ));
            }
        }
        "detail" => {
            if arguments.len() != 1 {
                return Err("apps detail requires exactly one <app-path|name>".into());
            }
            let installed = apps_windows::read_installed()?;
            let app = apps_windows::find_installed(&installed, &arguments[0])?;
            let value = json!({
                "app": app.entry,
                "publisher": app.publisher,
                "uninstall_command": app.uninstall,
                "items": [],
                "background": [],
                "receipts": [],
                "note": cli.detail_note,
            });
            (cli.inspect)(value);
        }
        "uninstall" => match uninstall_windows::run(arguments, cli.leftovers)? {
            Uninstalled::DryRun(value) => (cli.inspect)(value),
            Uninstalled::Ran {
                value,
                still_installed,
            } => {
                (cli.inspect)(value);
                if still_installed {
                    return Err(CliFailure {
                        body: None,
                        exit: 1,
                    });
                }
            }
        },
        other => return Err(format!("unknown apps command: {other}").into()),
    }
    Ok(())
}

#[cfg(unix)]
pub fn run(cli: &AppsCli<'_>, mut arguments: Vec<String>) -> Result<(), CliFailure> {
    if arguments.is_empty() {
        return Err("apps requires list, updates, detail or uninstall".into());
    }
    let sub = arguments.remove(0);
    match sub.as_str() {
        "list" => {
            require_empty(&arguments)?;
            let apps = app_manager::list_apps();
            (cli.inspect)(json!({"apps": apps}));
        }
        "updates" => {
            require_empty(&arguments)?;
            let report = app_manager::check_updates(false, &|_: &app_manager::AppUpdate| {});
            if cli.machine {
                let value = serde_json::to_value(&report).map_err(|e| e.to_string())?;
                (cli.print)(&value.to_string());
            } else {
                for row in &report.apps {
                    match row.state.as_str() {
                        "available" => (cli.print)(&format!(
                            "{}: update available {} (installed {}, via {})",
                            row.name,
                            row.latest_version.as_deref().unwrap_or("?"),
                            row.installed_version.as_deref().unwrap_or("?"),
                            row.source
                        )),
                        "app_store" => (cli.print)(&format!(
                            "{}: App Store (open it there to update)",
                            row.name
                        )),
                        _ => {}
                    }
                }
                let available = report
                    .apps
                    .iter()
                    .filter(|r| r.state == "available")
                    .count();
                (cli.print)(&format!(
                    "{available} update(s) available across {} apps",
                    report.apps.len()
                ));
            }
        }
        "detail" => {
            if arguments.len() != 1 {
                return Err("apps detail requires exactly one <app-path|bundle-id>".into());
            }
            let path = resolve_app(&arguments[0])?;
            let detail = app_manager::app_detail(&path)?;
            (cli.inspect)(serde_json::to_value(detail).map_err(|e| e.to_string())?);
        }
        "uninstall" => match uninstall::now(arguments)? {
            Uninstalled::DryRun(value) => (cli.inspect)(value),
            Uninstalled::Moved { value, app_failed } => {
                (cli.print)(&value.to_string());
                if app_failed {
                    return Err(CliFailure {
                        body: None,
                        exit: 1,
                    });
                }
            }
        },
        other => return Err(format!("unknown apps command: {other}").into()),
    }
    Ok(())
}
