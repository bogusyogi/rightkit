//! The verbs that read saved scans (`findings`, `explain`, `history`) and the loaders they share
//! with `find`, `browse` and `export`.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{CliFailure, require_empty, take_option};
use crate::export::{ActivityProjection, HistorySkip};
use crate::{cleanup_scan as cs, rules, store};

/// What the app supplies to the commands over saved scans.
pub struct HistoryCli<'a> {
    /// The state folder.
    pub state: &'a dyn Fn() -> Result<PathBuf, String>,
    pub rules: &'a [rules::Rule],
    /// Reads an environment variable.
    pub env: &'a dyn Fn(&str) -> Option<OsString>,
    /// The account home, where no `USERPROFILE` is used.
    pub account_home: &'a dyn Fn() -> PathBuf,
    /// The live clean-up scan of the app's engine.
    pub cleanup_scan: &'a dyn Fn(&Path) -> Result<cs::Report, String>,
}

fn wide(n: i128) -> Value {
    if let Ok(v) = i64::try_from(n) {
        json!(v)
    } else if let Ok(v) = u64::try_from(n) {
        json!(v)
    } else {
        Value::String(n.to_string())
    }
}
fn comparison_value(c: &crate::history::Comparison) -> Value {
    json!({
        "comparable": c.comparable,
        "attributed_growth_bytes": c.attributed_growth_bytes.map(wide),
        "logical_growth_bytes": c.logical_growth_bytes.map(wide),
        "reasons": c.reasons,
    })
}

fn cleanup_findings(
    app: &HistoryCli<'_>,
    rule: Option<&str>,
) -> Result<Vec<serde_json::Value>, String> {
    let home = if cfg!(windows) {
        (app.env)("USERPROFILE")
            .map(PathBuf::from)
            .ok_or_else(|| "USERPROFILE is unset".to_string())?
    } else {
        (app.account_home)()
    };
    let report = (app.cleanup_scan)(&home)?;
    report
        .findings
        .into_iter()
        .filter(|f| rule.is_none_or(|r| f.rule_id == r))
        .map(|f| {
            let mut value = serde_json::to_value(&f).map_err(|e| e.to_string())?;
            value["liveness"] = json!(f.reason);
            value["route"] = json!(f.action);
            value["logical_bytes"] = json!(f.apparent_bytes);
            value["attributed_bytes"] = json!(f.bytes);
            value["deletion_estimate_lower"] = json!(f.bytes);
            if !f.partial {
                value["deletion_estimate_upper"] = json!(f.bytes);
            }
            Ok(value)
        })
        .collect()
}

type LoadedHistory = (
    Vec<store::Snapshot>,
    Vec<Value>,
    Vec<String>,
    Vec<HistorySkip>,
);

pub(super) fn load_history(directory: &Path) -> Result<LoadedHistory, String> {
    let report = store::history_report(directory).map_err(|e| e.to_string())?;
    let mut diagnostics = Vec::new();
    let mut skips = Vec::new();
    for skipped in report.skipped {
        let event = json!({"event":"snapshot_skipped","file":skipped.file,"reason":skipped.reason});
        eprintln!("{event}");
        diagnostics.push(json!({"file":event["file"],"reason":event["reason"]}));
        skips.push(HistorySkip {
            file: event["file"].as_str().unwrap_or_default().to_owned(),
            reason: event["reason"].as_str().unwrap_or_default().to_owned(),
        });
    }
    Ok((
        report.snapshots,
        diagnostics,
        report.capability_notes,
        skips,
    ))
}

pub(super) fn load_activity_projection(
    directory: &Path,
    timestamp: u64,
) -> Result<ActivityProjection, String> {
    let activity_directory = directory.join("activity");
    match fs::symlink_metadata(&activity_directory) {
        Ok(metadata) if metadata.is_dir() => {
            let ledger = crate::activity::DurableActivityLedger::open(directory)
                .map_err(|e| e.to_string())?;
            Ok(ActivityProjection::from_ledger(&ledger, timestamp))
        }
        Ok(_) => Err("activity state path is not a directory".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(ActivityProjection::empty(timestamp))
        }
        Err(error) => Err(error.to_string()),
    }
}

pub fn findings(app: &HistoryCli<'_>, mut arguments: Vec<String>) -> Result<Value, CliFailure> {
    let rule = take_option(&mut arguments, "--rule")?;
    require_empty(&arguments)?;
    let (history, diagnostics, mut notes, _) = load_history(&(app.state)()?)?;
    let findings: Vec<_> = history
        .last()
        .map(|s| {
            s.findings
                .iter()
                .filter(|f| rule.as_ref().is_none_or(|r| &f.rule_id == r))
                .collect()
        })
        .unwrap_or_default();
    let explanations: Vec<_> = app
        .rules
        .iter()
        .filter(|r| {
            r.risk == rules::Risk::Explanation && rule.as_ref().is_none_or(|id| &r.id == id)
        })
        .collect();
    let mut findings: Vec<serde_json::Value> = findings
        .into_iter()
        .map(|f| serde_json::to_value(f).map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    // The saved scans need no engine: without one they are shown, and the note says what is missing.
    match cleanup_findings(app, rule.as_deref()) {
        Ok(found) => findings.extend(found),
        Err(why) => notes.push(format!("no clean-up findings: {why}")),
    }
    Ok(
        json!({"snapshot_id":history.last().map(|s| &s.id),"findings":findings,"explanations":explanations,"mode":"report_only","history_diagnostics":diagnostics,"capability_notes":notes}),
    )
}

pub fn explain(app: &HistoryCli<'_>, arguments: Vec<String>) -> Result<Value, CliFailure> {
    if arguments.len() != 1 {
        return Err("explain requires one finding or rule ID".into());
    }
    if let Some(rule) = app.rules.iter().find(|r| r.id == arguments[0]) {
        return Ok(json!(rule));
    }
    let (history, diagnostics, notes, _) = load_history(&(app.state)()?)?;
    let finding = history
        .iter()
        .rev()
        .flat_map(|s| &s.findings)
        .find(|f| f.id == arguments[0]);
    let (finding, rule_id) = match finding {
        Some(f) => (
            serde_json::to_value(f).map_err(|e| e.to_string())?,
            f.rule_id.clone(),
        ),
        None => {
            let found = cleanup_findings(app, None)?
                .into_iter()
                .find(|f| f["id"].as_str() == Some(arguments[0].as_str()));
            let f = found.ok_or("finding not present in local history")?;
            let rule_id = f["rule_id"].as_str().unwrap_or("").to_string();
            (f, rule_id)
        }
    };
    let rule = app.rules.iter().find(|r| r.id == rule_id);
    Ok(
        json!({"finding":finding,"rule":rule,"history_diagnostics":diagnostics,"capability_notes":notes}),
    )
}

pub fn history(app: &HistoryCli<'_>, arguments: Vec<String>) -> Result<Value, CliFailure> {
    require_empty(&arguments)?;
    let (history, diagnostics, notes, _) = load_history(&(app.state)()?)?;
    let rows: Vec<_> = history.iter().enumerate().map(|(index, snapshot)| {
                let comparison = index.checked_sub(1).map(|previous| crate::history::compare(&history[previous], snapshot));
                let folder_comparison = index.checked_sub(1).map(|previous| {
                    crate::folder_growth::compare_folders(&history[previous], snapshot, 100)
                });
                json!({"id":snapshot.id,"created_at":snapshot.created_at,"roots":snapshot.report.roots,"accounting":snapshot.report.accounting,"attributed_growth_bytes":comparison.as_ref().and_then(|c| c.attributed_growth_bytes).map(wide),"comparison":comparison.as_ref().map(comparison_value),"folder_comparison":folder_comparison,"findings_count":snapshot.findings.len()})
            }).collect();
    Ok(json!({"history":rows,"history_diagnostics":diagnostics,"capability_notes":notes}))
}
