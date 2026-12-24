//! The renders, caption sidecars and QA reports a project folder holds.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::render_qa::receipt::qa_dir;
use crate::render_qa::retranscribe::CHECK_ID;

/// The newest `.mp4` directly in `<project>/renders`, `None` when it holds none.
pub fn newest_render(project_dir: &Path) -> std::io::Result<Option<PathBuf>> {
    let mut newest: Option<(PathBuf, std::time::SystemTime)> = None;
    for entry in std::fs::read_dir(project_dir.join("renders"))?.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "mp4") {
            let m = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            if newest.as_ref().is_none_or(|(_, t)| m > *t) {
                newest = Some((path, m));
            }
        }
    }
    Ok(newest.map(|(p, _)| p))
}

/// The SRT delivered beside a render: same directory and stem, `.srt`. Nothing else is guessed.
pub fn sidecar_captions(render: &Path) -> Option<PathBuf> {
    let srt = render.with_extension("srt");
    srt.is_file().then_some(srt)
}

/// The persisted QA verdicts (`qa/<render-blake3>.report.json`) keyed by render hash. `issues`
/// counts the checks that did not pass, leaving out a speech check nobody asked for. Receipts
/// are not verified and unreadable reports are left out: [`crate::render_qa::verify_receipt`]
/// is the gate.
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
        let report = std::fs::read(entry.path())
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        if let Some(report) = report {
            let issues = report["checks"]
                .as_array()
                .map(|cs| {
                    cs.iter()
                        .filter(|c| c["status"].as_str() != Some("pass"))
                        .filter(|c| {
                            c["id"].as_str() != Some(CHECK_ID)
                                || c["status"].as_str() != Some("not_applicable")
                        })
                        .count()
                })
                .unwrap_or(0);
            out.push(json!({
                "render_hash": name.trim_end_matches(".report.json"),
                "status": report["status"],
                "issues": issues,
                "checks": report["checks"],
            }));
        }
    }
    Ok(out)
}
