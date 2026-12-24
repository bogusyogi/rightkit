//! The QA reports on file in a project, keyed by the hash of the render each one judged.

use std::path::Path;

use serde_json::{json, Value};

use super::receipt::qa_dir;

/// One entry per readable `qa/<render-blake3>.report.json`: `render_hash`, `status`, `issues`
/// (checks that did not pass) and `checks`. Receipts are not verified here; use
/// [`super::verify_receipt`] before relying on a verdict.
pub fn list_reports(project_dir: &Path) -> std::io::Result<Vec<Value>> {
    let root = qa_dir(project_dir);
    let mut out = Vec::new();
    if !root.is_dir() {
        return Ok(out);
    }
    for entry in std::fs::read_dir(&root)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".report.json") {
            continue;
        }
        let hash = name.trim_end_matches(".report.json");
        let Some(report) = std::fs::read(entry.path())
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        else {
            continue;
        };
        let issues = report["checks"].as_array().map_or(0, |checks| {
            checks
                .iter()
                .filter(|c| c["status"].as_str() != Some("pass"))
                .count()
        });
        out.push(json!({
            "render_hash": hash,
            "status": report["status"],
            "issues": issues,
            "checks": report["checks"],
        }));
    }
    Ok(out)
}
