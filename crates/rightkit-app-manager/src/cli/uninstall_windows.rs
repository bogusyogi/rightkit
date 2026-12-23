//! `apps uninstall` on Windows: starting the app's own registered uninstaller.

use std::os::windows::process::CommandExt;

use serde_json::{Value, json};

use super::{CliFailure, take_flag};
use crate::apps_windows;

/// What [`run`] did.
pub enum Uninstalled {
    /// Nothing changed; `--yes` starts the uninstaller.
    DryRun(Value),
    /// The uninstaller ran to its end.
    Ran { value: Value, still_installed: bool },
}

/// `leftovers` names where the app offers leftover folders, as it reads after "in".
pub fn run(mut args: Vec<String>, leftovers: &str) -> Result<Uninstalled, CliFailure> {
    let yes = take_flag(&mut args, "--yes");
    if args
        .iter()
        .any(|a| a == "--include" || a == "--only-preselected")
    {
        return Err(format!(
            "leftover selection is only in {leftovers}; this command starts the app's own uninstaller"
        )
        .into());
    }
    if args.len() != 1 {
        return Err("apps uninstall requires exactly one <app-path|name>".into());
    }
    let installed = apps_windows::read_installed()?;
    let app = apps_windows::find_installed(&installed, &args[0])?;
    if let Some(reason) = &app.entry.protected {
        return Err(reason.clone().into());
    }
    let command = app
        .uninstall
        .clone()
        .ok_or_else(|| CliFailure::from("This app registered no uninstaller."))?;
    if !yes {
        return Ok(Uninstalled::DryRun(json!({
            "dry_run": true,
            "app": app.entry.path,
            "would_start_uninstaller": command,
            "note": "Nothing was changed. Add --yes to start the app's own uninstaller.",
        })));
    }
    let path = app.entry.path.clone();
    let mut uninstaller = rightkit_child_process::OwnedCommand::new("cmd.exe");
    uninstaller
        .command_mut()
        .raw_arg(format!("/S /C \"{command}\""));
    let status = uninstaller
        .spawn_uncontained_detached()
        .map_err(|e| format!("Could not start the uninstaller: {e}"))?
        .wait()
        .map_err(|e| format!("Could not wait for the uninstaller: {e}"))?;
    let still_installed = apps_windows::read_installed()?
        .iter()
        .any(|a| a.entry.path.eq_ignore_ascii_case(&path));
    Ok(Uninstalled::Ran {
        value: json!({
            "app": path,
            "uninstaller_exit_code": status.code(),
            "still_installed": still_installed,
            "leftovers": format!("not touched; choose them in {leftovers}"),
        }),
        still_installed,
    })
}
