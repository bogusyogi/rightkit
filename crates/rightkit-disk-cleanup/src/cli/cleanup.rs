use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use super::{CliFailure, require_empty, take_flag, take_option};
use crate::cleanup_scan as cs;

/// How long a `cleanup_scan` or `cleanup_apply` call waits for its answer.
pub const LONG_CALL_WAIT: Duration = Duration::from_secs(420);

/// Whether the engine takes long enough over `method` to need [`LONG_CALL_WAIT`].
pub fn is_long_call(method: &str) -> bool {
    matches!(method, "cleanup_scan" | "cleanup_apply")
}

/// `home` where the cleanup commands run: macOS and Windows.
pub fn supported_home(home: PathBuf) -> Result<PathBuf, String> {
    if cfg!(target_os = "macos") || cfg!(windows) {
        Ok(home)
    } else {
        Err("cleanup from the CLI is available on macOS and Windows only".into())
    }
}

/// The engine's `cleanup_scan` answer as a report.
pub fn scan_report(answer: Value) -> Result<cs::Report, String> {
    serde_json::from_value(answer)
        .map_err(|e| format!("the engine's cleanup_scan answer could not be read: {e}"))
}

/// What the app supplies to the cleanup commands.
pub struct CleanupCli<'a> {
    /// The app's command as the user types it.
    pub command: &'a str,
    pub plan_help: &'a str,
    pub apply_help: &'a str,
    /// The account home, or why cleanup is not available here.
    pub home: &'a dyn Fn() -> Result<PathBuf, String>,
    /// Calls the app's engine: `cleanup_scan`, `cleanup_apply`, `cleanup_history` or
    /// `cleanup_restore`. The error is the message to show.
    pub engine: &'a dyn Fn(&str, Value) -> Result<Value, String>,
    /// Refuses a command the app has switched off.
    pub admit: &'a dyn Fn(&str) -> Result<(), CliFailure>,
    pub emit: &'a dyn Fn(Value),
}

fn engine_answer<T: serde::de::DeserializeOwned>(
    app: &CleanupCli<'_>,
    method: &str,
    params: Value,
) -> Result<T, String> {
    serde_json::from_value((app.engine)(method, params)?)
        .map_err(|e| format!("the engine's {method} answer could not be read: {e}"))
}

#[derive(serde::Deserialize)]
struct HistoryReply {
    actions: Vec<cs::Activity>,
    #[serde(default)]
    warnings: Vec<String>,
}

fn apply_requests(
    app: &CleanupCli<'_>,
    requests: &[cs::Request],
    id: &str,
    run_id: &str,
) -> Result<cs::ApplyResult, String> {
    engine_answer(
        app,
        "cleanup_apply",
        json!({ "items": requests, "plan": id, "run": run_id }),
    )
}

fn restore_candidates(app: &CleanupCli<'_>) -> Result<Vec<cs::Activity>, String> {
    Ok(engine_answer::<HistoryReply>(app, "cleanup_history", json!({}))?.actions)
}

fn history_items(app: &CleanupCli<'_>) -> Result<(Vec<cs::Activity>, Vec<String>), String> {
    let reply: HistoryReply = engine_answer(app, "cleanup_history", json!({}))?;
    Ok((reply.actions, reply.warnings))
}

fn restore_items(app: &CleanupCli<'_>, id: &str) -> Result<cs::RestoreResult, String> {
    engine_answer(app, "cleanup_restore", json!({ "id": id }))
}

fn digits(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
}

fn plan_digits<'a>(id: &'a str, command: &str) -> Result<&'a str, String> {
    id.strip_prefix("plan-")
        .filter(|rest| digits(rest))
        .ok_or_else(|| format!("not a plan id issued by `{command} plan`: {id}"))
}

fn plan_file(state: &Path, id: &str) -> PathBuf {
    state.join("cleanup-plans").join(format!("{id}.json"))
}

const CLAIMED_PLANS_KEPT: usize = 200;

fn already_applied(home: &Path, run: Option<String>, command: &str) -> String {
    match run {
        Some(run) if !cs::run_started(home, &run) => format!(
            "this plan was claimed by run {run}, which did not start; nothing was moved. \
             Make a fresh plan with `{command} plan`"
        ),
        Some(run) => {
            format!("this plan was already applied (run {run}); see `{command} cleanup-history`")
        }
        None => format!(
            "this plan was already claimed by another apply that left no run id; \
             see `{command} cleanup-history`"
        ),
    }
}

fn ensure_fresh(id: &str, command: &str) -> Result<(), String> {
    let made: u128 = plan_digits(id, command)?
        .parse()
        .map_err(|_| format!("not a plan id issued by `{command} plan`: {id}"))?;
    let age_ms = unix_millis().saturating_sub(made);
    if age_ms > u128::from(cs::PLAN_EXPIRY_SECS) * 1000 {
        return Err(format!(
            "this plan is more than {} hours old, so it was not applied; \
             make a fresh one with `{command} plan`",
            cs::PLAN_EXPIRY_SECS / 3600
        ));
    }
    Ok(())
}

fn prune_claimed(state: &Path) {
    let Ok(entries) = fs::read_dir(state.join("cleanup-plans")) else {
        return;
    };
    let mut claimed: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().contains(".claimed-"))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    claimed.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    for (_, path) in claimed.into_iter().skip(CLAIMED_PLANS_KEPT) {
        if let Err(error) = fs::remove_file(&path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("could not remove the old plan {}: {error}", path.display());
        }
    }
}

fn unix_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn wants_help(args: &[String]) -> bool {
    args.iter().any(|a| a == "--help" || a == "-h")
}

fn take_list(args: &mut Vec<String>, flag: &str) -> Result<Vec<String>, String> {
    let mut values = Vec::new();
    let mut seen = false;
    while let Some(index) = args.iter().position(|s| s == flag) {
        args.remove(index);
        if index >= args.len() || args[index].starts_with('-') {
            return Err(format!("{flag} requires a value"));
        }
        let value = args.remove(index);
        seen = true;
        values.extend(
            value
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        );
    }
    if seen && values.is_empty() {
        return Err(format!("{flag} requires a finding id"));
    }
    values.sort();
    values.dedup();
    Ok(values)
}

fn closeness(a: &str, b: &str) -> (usize, usize) {
    let prefix = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    let same = a.bytes().zip(b.bytes()).filter(|(x, y)| x == y).count();
    (prefix, same)
}

fn close_ids(id: &str, findings: &[cs::Finding]) -> Vec<String> {
    let mut scored: Vec<((usize, usize), &str)> = findings
        .iter()
        .map(|f| (closeness(id, &f.id), f.id.as_str()))
        .filter(|((prefix, same), _)| *prefix >= 2 || same * 2 >= id.len())
        .collect();
    scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    let mut out: Vec<String> = Vec::new();
    for (_, candidate) in scored {
        if out.len() == 5 {
            break;
        }
        if !out.iter().any(|known| known == candidate) {
            out.push(candidate.to_owned());
        }
    }
    out
}

fn check_finding_ids(
    ids: &[String],
    findings: &[cs::Finding],
    command: &str,
) -> Result<(), String> {
    for id in ids {
        if !findings.iter().any(|f| f.id == *id) {
            let close = close_ids(id, findings);
            let hint = if close.is_empty() {
                String::new()
            } else {
                format!("; closest ids: {}", close.join(", "))
            };
            return Err(format!(
                "unknown finding id {id}{hint}. List finding ids with `{command} findings`"
            ));
        }
    }
    Ok(())
}

fn selected(f: &cs::Finding, rule: Option<&str>, ids: &[String]) -> bool {
    if rule.is_none() && ids.is_empty() {
        return true;
    }
    rule.is_some_and(|r| f.rule_id == r) || ids.contains(&f.id)
}

pub fn plan(app: &CleanupCli<'_>, mut args: Vec<String>, state: &Path) -> Result<(), CliFailure> {
    let command = app.command;
    if wants_help(&args) {
        println!("{}", app.plan_help);
        return Ok(());
    }
    (app.admit)("cleanup_plan")?;
    let rule = take_option(&mut args, "--rule")?;
    let finding_ids = take_list(&mut args, "--finding")?;
    require_empty(&args)?;
    let home = (app.home)()?;
    let report: cs::Report = engine_answer(app, "cleanup_scan", json!({}))?;
    check_finding_ids(&finding_ids, &report.findings, command)?;
    let mut requests = Vec::new();
    let mut items = Vec::new();
    let mut not_offered = Vec::new();
    for f in report
        .findings
        .iter()
        .filter(|f| selected(f, rule.as_deref(), &finding_ids))
    {
        if f.eligible && f.preselected && f.risk != cs::RuleRisk::Info {
            requests.push(cs::Request {
                rule_id: f.rule_id.clone(),
                path: f.path.clone(),
                dev: f.dev.clone(),
                ino: f.ino.clone(),
            });
            items.push(json!({"finding_id": f.id, "rule_id": f.rule_id, "name": f.name, "path": f.path, "bytes": f.bytes, "partial": f.partial, "upper_bound": f.upper_bound}));
        } else {
            not_offered.push(json!({"finding_id": f.id, "rule_id": f.rule_id, "path": f.path, "eligible": f.eligible, "reason": f.reason}));
        }
    }
    let mut value = json!({
        "schema_version": 1,
        "plan_id": null,
        "items": items,
        "not_offered": not_offered,
        "note": "Nothing was moved. Items are re-validated again when applied. Each item's bytes is an estimate from allocated size, not logical size; when upper_bound is true it is the most that deleting the item could free (hard links or clones may free less). Items go to the Trash, which frees nothing until it is emptied; the apply result's free_space is the observed change.",
    });
    if !requests.is_empty() {
        let id = format!("plan-{}", unix_millis());
        let file = plan_file(state, &id);
        let body = json!({
            "schema_version": 1,
            "id": id,
            "home": home.to_string_lossy(),
            "requests": requests,
            "items": items,
        });
        let folder = file
            .parent()
            .ok_or_else(|| "the plan file has no folder".to_string())?;
        fs::create_dir_all(folder).map_err(|e| e.to_string())?;
        let plan = serde_json::to_vec_pretty(&body).map_err(|e| e.to_string())?;
        rightkit_fs::atomic_write_with_options(
            &file,
            rightkit_fs::AtomicWriteOptions {
                durable: false,
                privacy: rightkit_fs::Privacy::OwnerOnlyUnixInheritWindows,
                ..Default::default()
            },
            |out| std::io::Write::write_all(out, &plan),
        )
        .map_err(|e| e.to_string())?;
        value["plan_id"] = json!(id);
        value["next"] = json!(format!("{command} apply {id} --yes"));
    }
    (app.emit)(value);
    Ok(())
}

fn load_plan(
    state: &Path,
    id: &str,
    home: &Path,
    command: &str,
) -> Result<(Vec<cs::Request>, Vec<Value>), String> {
    plan_digits(id, command)?;
    let text = fs::read_to_string(plan_file(state, id)).map_err(|_| {
        match cs::plan_claim_run(&plan_file(state, id)) {
            Some(run) => already_applied(home, Some(run), command),
            None => format!("no such plan (it may be applied already): {id}"),
        }
    })?;
    let body: Value = serde_json::from_str(&text).map_err(|_| "the plan file is damaged")?;
    if body["schema_version"] != 1 || body["id"] != id {
        return Err("the plan file is not a plan this version issued".into());
    }
    if body["home"].as_str() != Some(home.to_string_lossy().as_ref()) {
        return Err("this plan was made for a different home folder".into());
    }
    let requests: Vec<cs::Request> = serde_json::from_value(body["requests"].clone())
        .map_err(|_| "the plan file is damaged".to_string())?;
    let items = body["items"].as_array().cloned().unwrap_or_default();
    Ok((requests, items))
}

pub fn apply(app: &CleanupCli<'_>, mut args: Vec<String>, state: &Path) -> Result<(), CliFailure> {
    let command = app.command;
    if wants_help(&args) {
        println!("{}", app.apply_help);
        return Ok(());
    }
    (app.admit)("cleanup_apply")?;
    let yes = take_flag(&mut args, "--yes");
    if args.len() != 1 {
        return Err(
            format!("apply requires exactly one <plan-id> issued by `{command} plan`").into(),
        );
    }
    let id = args.remove(0);
    plan_digits(&id, command)?;
    let home = (app.home)()?;
    let (requests, items) = load_plan(state, &id, &home, command)?;
    ensure_fresh(&id, command)?;
    if !yes {
        (app.emit)(json!({
            "dry_run": true,
            "plan_id": id,
            "would_move_to_trash": items,
            "note": "Nothing was moved. Add --yes to apply; each item is re-validated first and skipped if it changed.",
        }));
        return Ok(());
    }
    (app.engine)("cleanup_history", json!({}))?;
    let run_id = cs::mint_run_id();
    let claim = cs::claim_plan(&plan_file(state, &id), &run_id)?;
    if let cs::PlanClaim::AlreadyApplied(run) = claim {
        return Err(already_applied(&home, run, command).into());
    }
    prune_claimed(state);
    let result = apply_requests(app, &requests, &id, &run_id).map_err(|e| {
        format!(
            "plan {id} was claimed by run {run_id} but did not finish: {e}. \
             Check `{command} cleanup-history` before planning again."
        )
    })?;
    let none_moved = result.moved_items == 0;
    (app.emit)(json!({"dry_run": false, "plan_id": id, "result": result}));
    if none_moved {
        return Err(CliFailure {
            body: None,
            exit: 1,
        });
    }
    Ok(())
}

pub fn restore(app: &CleanupCli<'_>, mut args: Vec<String>) -> Result<(), CliFailure> {
    let command = app.command;
    (app.admit)("cleanup_restore")?;
    let yes = take_flag(&mut args, "--yes");
    if args.len() != 1 || !digits(&args[0]) {
        return Err(format!(
            "restore requires exactly one <activity-id> from `{command} cleanup-history`"
        )
        .into());
    }
    let id = args.remove(0);
    (app.home)()?;
    let activity = restore_candidates(app)?
        .into_iter()
        .find(|a| a.id == id)
        .ok_or_else(|| format!("no such cleanup action: {id}"))?;
    if !yes {
        let pending: Vec<_> = activity.items.iter().filter(|i| !i.restored).collect();
        (app.emit)(json!({
            "dry_run": true,
            "activity_id": id,
            "would_restore": pending,
            "note": "Nothing was moved. Add --yes to restore; an item goes back only if it is still in the Trash and its original path is free.",
        }));
        return Ok(());
    }
    let result = restore_items(app, &id)?;
    let none = result.restored_items == 0 && !result.skipped.is_empty();
    (app.emit)(json!({"dry_run": false, "activity_id": id, "result": result}));
    if none {
        return Err(CliFailure {
            body: None,
            exit: 1,
        });
    }
    Ok(())
}

pub fn history(app: &CleanupCli<'_>, args: Vec<String>) -> Result<(), CliFailure> {
    (app.admit)("cleanup_history")?;
    require_empty(&args)?;
    (app.home)()?;
    let (actions, warnings) = history_items(app)?;
    let mut value = json!({"actions": actions});
    if !warnings.is_empty() {
        value["warnings"] = json!(warnings);
    }
    (app.emit)(value);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_issued_plan_ids_are_read_and_an_old_one_is_refused() {
        assert_eq!(plan_digits("plan-42", "host").unwrap(), "42");
        assert!(
            plan_digits("plan-../x", "host")
                .unwrap_err()
                .contains("`host plan`")
        );
        assert!(ensure_fresh("plan-1", "host").is_err());
        assert!(ensure_fresh(&format!("plan-{}", unix_millis()), "host").is_ok());
    }

    #[test]
    fn finding_flags_split_on_commas_and_need_a_value() {
        let mut args: Vec<String> = ["--finding", "b,a", "--finding", "a"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(take_list(&mut args, "--finding").unwrap(), ["a", "b"]);
        assert!(args.is_empty());
        let mut bare = vec!["--finding".to_string()];
        assert!(take_list(&mut bare, "--finding").is_err());
    }
}
