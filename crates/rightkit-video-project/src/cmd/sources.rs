//! `source.list`, `source.verify` and `source.relink`.

use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::engine::{bad, find_source, transcript_path};
use crate::relink::{plan_relink, relink_by_search, relink_source, verify_sources};
use crate::{Access, Project, ProjectError};

pub fn m_source_list(dir: &Path) -> Result<Value, ProjectError> {
    let p = Project::open(dir, Access::Read)?;
    let sources: Vec<Value> = p
        .meta
        .sources
        .iter()
        .map(|r| {
            let path = p.source_path(r);
            json!({
                "id": r.id.as_str(),
                "name": r.name,
                "mode": r.mode,
                "path": path.display().to_string(),
                "size": r.size,
                "added": r.added,
                "exists": path.is_file(),
                "has_transcript": transcript_path(&p.dir, r.id.as_str()).is_file(),
            })
        })
        .collect();
    Ok(json!({"sources": sources}))
}

pub fn m_source_verify(
    dir: &Path,
    params: &Value,
    progress: &mut dyn FnMut(&Value),
) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        search_folders: Option<Vec<PathBuf>>,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let p = Project::open(dir, Access::Read)?;
    let checks = verify_sources(&p, &q.search_folders.unwrap_or_default(), |pr| {
        progress(&json!({"event":"source.verify","completed": pr.completed, "total": pr.total}));
    });
    let ok = checks.iter().all(|c| c.is_ok());
    Ok(json!({"ok": ok, "checks": checks}))
}

pub fn m_source_relink(dir: &Path, params: &Value, dry_run: bool) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        source: Option<String>,
        path: Option<PathBuf>,
        search_folders: Option<Vec<PathBuf>>,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let mut p = Project::open(dir, if dry_run { Access::Read } else { Access::Write })?;
    if dry_run {
        let relinks = match (&q.source, &q.path) {
            (Some(source), Some(path)) => {
                let record = find_source(&p, source)?;
                let (id, size) = crate::source::hash_file(path)?;
                if id != record.id || size != record.size {
                    return Err(bad(
                        "replacement media does not match immutable source identity",
                    ));
                }
                json!([{"source_id": record.id, "path": path}])
            }
            (None, None) => json!(plan_relink(
                &p,
                q.search_folders.as_deref().unwrap_or_default()
            )),
            _ => return Err(bad("pass either {source, path} or {search_folders}")),
        };
        return Ok(json!({"dry_run": true, "status": "planned", "relinks": relinks}));
    }
    match (q.source, q.path) {
        (Some(source), Some(path)) => {
            let record = find_source(&p, &source)?.clone();
            let r = relink_source(&mut p, record.id.as_str(), &path, "manual", Utc::now())
                .map_err(|e| bad(e.to_string()))?;
            Ok(json!({"status": "relinked", "relinks": [r]}))
        }
        (None, None) => {
            let folders = q.search_folders.unwrap_or_default();
            let rs =
                relink_by_search(&mut p, &folders, Utc::now()).map_err(|e| bad(e.to_string()))?;
            Ok(json!({"status": "relinked", "relinks": rs}))
        }
        _ => Err(bad(
            "pass either {source, path} or {search_folders} (all missing sources)",
        )),
    }
}
