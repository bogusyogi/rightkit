//! `uninstall-plan` and `uninstall-apply`: what `apps uninstall` would move, saved as a
//! single-use plan and run later.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{CliFailure, take_flag};
use crate::app_manager;
use crate::app_manager::uninstall_plan::{self as plans, PlanWording};

/// What the app supplies to the uninstall plan commands.
pub struct UninstallCli<'a> {
    /// The app's command as the user types it.
    pub command: &'a str,
    pub plan_help: &'a str,
    pub apply_help: &'a str,
    /// The bundle path for an `<app-path|bundle-id>` argument.
    pub resolve_app: &'a dyn Fn(&str) -> Result<String, String>,
    pub resolve_path: &'a dyn Fn(&str) -> Result<PathBuf, String>,
    pub home: &'a dyn Fn() -> PathBuf,
    /// Refuses a command the app has switched off.
    pub admit: &'a dyn Fn(&str) -> Result<(), CliFailure>,
    pub emit: &'a dyn Fn(Value),
}

/// The app `args` names and the paths its flags select for removal.
fn selection(
    app: &UninstallCli<'_>,
    mut args: Vec<String>,
    verb: &str,
) -> Result<(String, app_manager::AppDetail, Vec<String>), CliFailure> {
    let mut includes = Vec::new();
    while let Some(index) = args.iter().position(|a| a == "--include") {
        args.remove(index);
        if index >= args.len() || args[index].starts_with('-') {
            return Err("--include requires a value".into());
        }
        includes.push(args.remove(index));
    }
    if let Some(index) = args.iter().position(|a| a == "--only-preselected") {
        args.remove(index);
        if !includes.is_empty() {
            return Err("--only-preselected cannot be combined with --include".into());
        }
    }
    if args.len() != 1 {
        return Err(format!("{verb} requires exactly one <app-path|bundle-id>").into());
    }
    let path = (app.resolve_app)(&args[0])?;
    let detail = app_manager::app_detail(&path)?;
    if let Some(reason) = &detail.app.protected {
        return Err(format!("{} is not removable here: {reason}", detail.app.name).into());
    }
    let mut items: Vec<String> = detail
        .items
        .iter()
        .filter(|i| i.preselected)
        .map(|i| i.path.clone())
        .collect();
    for include in includes {
        let include = (app.resolve_path)(&include)?.to_string_lossy().into_owned();
        if !detail.items.iter().any(|i| i.path == include) {
            return Err(format!("not a related item of this app: {include}").into());
        }
        if !items.contains(&include) {
            items.push(include);
        }
    }
    if items.is_empty() {
        return Err("nothing is selected to move".into());
    }
    Ok((path, detail, items))
}

/// What [`now`] did.
pub enum Uninstalled {
    /// Nothing changed; `--yes` uninstalls.
    DryRun(Value),
    Moved {
        value: Value,
        app_failed: bool,
    },
}

/// `apps uninstall`: the same selection as a plan, carried out at once with `--yes`.
pub fn now(app: &UninstallCli<'_>, mut args: Vec<String>) -> Result<Uninstalled, CliFailure> {
    let yes = take_flag(&mut args, "--yes");
    let (path, detail, items) = selection(app, args, "apps uninstall")?;
    if !yes {
        return Ok(Uninstalled::DryRun(json!({
            "dry_run": true,
            "app": detail.app.name,
            "running": detail.app.running,
            "would_quit_first": detail.app.running,
            "would_move_to_trash": items,
            "note": "Nothing was changed. Add --yes to uninstall: the app is quit gracefully, each item is re-validated, and items go to the Trash.",
        })));
    }
    let result = app_manager::uninstall(&path, detail.app.bundle_id.as_deref(), &items)?;
    let app_failed = result.failed.iter().any(|f| f.path == detail.app.path)
        || (!result.moved.iter().any(|m| m.path == detail.app.path)
            && items.contains(&detail.app.path));
    Ok(Uninstalled::Moved {
        value: json!({
            "app": detail.app.name,
            "moved": result.moved,
            "failed": result.failed,
            "bytes_moved": result.bytes_moved,
            "note": "Moved to the Trash: up to bytes_moved on disk. Space is not freed until the Trash is emptied.",
            "activity_id": result.activity_id,
        }),
        app_failed,
    })
}

fn wants_help(args: &[String]) -> bool {
    args.iter().any(|a| a == "--help" || a == "-h")
}

pub fn plan(app: &UninstallCli<'_>, mut args: Vec<String>, state: &Path) -> Result<(), CliFailure> {
    let command = app.command;
    if wants_help(&args) {
        println!("{}", app.plan_help);
        return Ok(());
    }
    (app.admit)("uninstall_plan")?;
    let _ = take_flag(&mut args, "--yes");
    let (_, detail, items) = selection(app, args, "uninstall-plan")?;
    let (planned_app, planned) = app_manager::plan_uninstall(&detail, &items)?;
    let home = (app.home)();
    let id = plans::save_plan(state, &home, &planned_app, &planned)?;
    (app.emit)(json!({
        "dry_run": true,
        "plan_id": id,
        "app": detail.app.name,
        "running": detail.app.running,
        "would_quit_first": detail.app.running,
        "would_move_to_trash": items,
        "items": planned,
        "note": "Nothing was moved. The plan is re-checked against the live system when applied.",
        "next": format!("{command} uninstall-apply {id} --yes"),
    }));
    Ok(())
}

pub fn apply(
    app: &UninstallCli<'_>,
    mut args: Vec<String>,
    state: &Path,
) -> Result<(), CliFailure> {
    let command = app.command;
    let wording = PlanWording {
        plan_command: &format!("{command} uninstall-plan"),
        list_command: &format!("{command} apps list"),
    };
    if wants_help(&args) {
        println!("{}", app.apply_help);
        return Ok(());
    }
    (app.admit)("uninstall_apply")?;
    let yes = take_flag(&mut args, "--yes");
    if args.len() != 1 {
        return Err(format!(
            "uninstall-apply requires exactly one <plan-id> issued by `{command} uninstall-plan`"
        )
        .into());
    }
    let id = args.remove(0);
    plans::plan_digits(&id, &wording)?;
    let home = (app.home)();
    let (planned_app, items) = plans::load_plan(state, &id, &home, &wording)?;
    plans::ensure_fresh(&id, &wording)?;
    if !yes {
        let check = app_manager::check_plan(&planned_app, &items)?;
        (app.emit)(json!({
            "dry_run": true,
            "plan_id": id,
            "app": planned_app.name,
            "would_move_to_trash": check.items,
            "would_skip": check.skipped,
            "note": "Nothing was moved. Add --yes to apply; the app is quit gracefully if running, and each item is re-checked first and skipped if it changed.",
        }));
        return Ok(());
    }
    let claim = plans::claim(state, &id, &wording)?;
    let outcome = match app_manager::uninstall_planned(&planned_app, &items) {
        Ok(outcome) => outcome,
        Err(error) => {
            plans::record_result(&claim.record, plans::refused_report(&error));
            return Err(format!(
                "plan {id} was claimed by run {} and nothing was moved: {error}. \
                 Make a fresh plan with `{command} uninstall-plan` to try again.",
                claim.run_id
            )
            .into());
        }
    };
    let (value, app_failed) = plans::applied_report(&id, &planned_app, &outcome);
    plans::record_result(&claim.record, value.clone());
    (app.emit)(value);
    if app_failed {
        return Err(CliFailure {
            body: None,
            exit: 1,
        });
    }
    Ok(())
}
