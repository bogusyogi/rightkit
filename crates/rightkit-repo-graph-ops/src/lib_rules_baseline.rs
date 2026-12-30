//! Native port of `blueprint/src/lib/rules/baseline.mjs` (D41).
//!
//! A baseline stores finding fingerprints and the generation they were captured at; changed-slice
//! mode reports only the findings a baseline does not know while keeping the total. The legacy
//! named baselines lived in one process's memory; here each is a JSON file in the repository's
//! `rules-baselines` state directory, so a capture outlives the process that made it.

use crate::api::BlueprintError;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// The directory holding a repository's named rules baselines.
pub fn baselines_dir(root: &Path) -> PathBuf {
    crate::graph_dir::repo_state_dir(root).join("rules-baselines")
}

/// A rule finding as a baseline stores it.
pub fn rule_finding_value(finding: &crate::lib_rules_evaluate::RuleFinding) -> Value {
    json!({
        "fingerprint": finding.fingerprint, "ruleId": finding.rule_id,
        "path": finding.source, "name": finding.target, "specifier": null,
    })
}

/// The fingerprints a baseline (`{ findings: [{ fingerprint }] }`) knows.
pub fn baseline_fingerprint_set(baseline: Option<&Value>) -> BTreeSet<String> {
    baseline
        .and_then(|value| value.get("findings"))
        .and_then(Value::as_array)
        .map(|findings| {
            findings
                .iter()
                .filter_map(|finding| finding.get("fingerprint").and_then(Value::as_str))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Changed-slice mode: the findings (each with a `fingerprint`) a baseline does not know, with
/// the total retained. A finding is never reported as worsened: a fingerprint carries no severity.
pub fn changed_slice(findings: &[Value], baseline: Option<&Value>) -> Value {
    let known = baseline_fingerprint_set(baseline);
    let new_findings: Vec<&Value> = findings
        .iter()
        .filter(|finding| {
            !finding
                .get("fingerprint")
                .and_then(Value::as_str)
                .is_some_and(|fingerprint| known.contains(fingerprint))
        })
        .collect();
    json!({
        "total": findings.len(),
        "newCount": new_findings.len(),
        "worsenedCount": 0,
        "findings": new_findings,
        "retainedTotal": findings.len(),
    })
}

fn file_name(name: &str) -> String {
    let mut out = String::new();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    format!("{out}.json")
}

fn failed(error: std::io::Error) -> BlueprintError {
    BlueprintError::new("baseline_store_failed", error.to_string())
}

/// Capture a named baseline of `generation_id`; an existing capture of the same name is replaced.
/// Answers `{ name, generationId, findingsFingerprints, findingCount, createdAt }`.
pub fn capture_named_baseline(
    dir: &Path,
    name: &str,
    generation_id: &str,
    findings: &[Value],
    created_at: Option<&str>,
) -> Result<Value, BlueprintError> {
    let clean = name.trim();
    if clean.is_empty() {
        return Err(BlueprintError::new(
            "baseline_name_invalid",
            "baseline name is required",
        ));
    }
    if generation_id.is_empty() {
        return Err(BlueprintError::new(
            "baseline_generation_missing",
            "generationId is required",
        ));
    }
    let fingerprints: Vec<String> = baseline_fingerprint_set(Some(&json!({"findings": findings})))
        .into_iter()
        .collect();
    let created = created_at
        .map(str::to_owned)
        .unwrap_or_else(crate::iso_time::iso_now);
    let stored: Vec<Value> = findings
        .iter()
        .map(|finding| {
            json!({
                "fingerprint": finding.get("fingerprint"), "ruleId": finding.get("ruleId"),
                "path": finding.get("path"), "name": finding.get("name"),
                "specifier": finding.get("specifier"),
            })
        })
        .collect();
    let summary = json!({
        "name": clean, "generationId": generation_id,
        "findingsFingerprints": fingerprints, "findingCount": findings.len(), "createdAt": created,
    });
    let mut record = summary.clone();
    record["findings"] = json!(stored);
    fs::create_dir_all(dir).map_err(failed)?;
    crate::incremental_phase2::write_json_atomic(&dir.join(file_name(clean)), &record)?;
    Ok(summary)
}

fn read_record(path: &Path) -> Option<Value> {
    let record: Value = serde_json::from_str(&fs::read_to_string(path).ok()?).ok()?;
    record.get("name").and_then(Value::as_str)?;
    Some(record)
}

/// The captured baselines, by name.
pub fn list_named_baselines(dir: &Path) -> Vec<Value> {
    let mut records: Vec<Value> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .filter_map(|entry| read_record(&entry.path()))
        .map(|record| {
            json!({
                "name": record["name"], "generationId": record["generationId"],
                "findingsFingerprints": record["findingsFingerprints"],
                "findingCount": record["findingCount"], "createdAt": record["createdAt"],
            })
        })
        .collect();
    records.sort_by(|left, right| {
        left["name"]
            .as_str()
            .unwrap_or_default()
            .cmp(right["name"].as_str().unwrap_or_default())
    });
    records
}

/// One captured baseline with its findings, or `None`.
pub fn get_named_baseline(dir: &Path, name: &str) -> Option<Value> {
    read_record(&dir.join(file_name(name.trim())))
}

/// Remove every captured baseline.
pub fn clear_named_baselines(dir: &Path) -> Result<(), BlueprintError> {
    if !dir.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(dir).map_err(failed)?.flatten() {
        if entry.path().extension().is_some_and(|ext| ext == "json") {
            fs::remove_file(entry.path()).map_err(failed)?;
        }
    }
    Ok(())
}
