//! `renders.delete`: removes one export and its render record.

use std::path::Path;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::engine::bad;
use crate::{Access, Project, ProjectError};

fn delete_error(path: &Path, e: rightkit_fs::FsError) -> ProjectError {
    ProjectError::io(
        format!("removing {}", path.display()),
        std::io::Error::other(e),
    )
}

/// Removes one export file plus its `.render.json` record. Sources and the timeline are
/// untouched; rendering again restores it. The delete is permanent, with no trash.
pub fn m_renders_delete(dir: &Path, params: &Value, dry_run: bool) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        name: String,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let name = Path::new(&q.name)
        .file_name()
        .filter(|n| *n == q.name.as_str())
        .ok_or_else(|| bad("render name must be a file name in renders/"))?;
    let p = Project::open(dir, Access::Read)?;
    let file = p.dir.join("renders").join(name);
    if !file.is_file() {
        return Err(bad(format!("no render {:?} in this project", q.name)));
    }
    if dry_run {
        return Ok(
            json!({"dry_run": true, "would": {"command": "renders.delete", "name": q.name}}),
        );
    }
    // `StateDir` pins the renders folder, so no path swap or symlink can redirect the unlink: a
    // symlink is removed itself, a Windows reparse point is refused, a missing name is
    // `Ok(false)`, and a failed directory sync reports an entry that is already gone.
    let renders = p.dir.join("renders");
    let state =
        rightkit_fs::StateDir::open_shared(&renders).map_err(|e| delete_error(&renders, e))?;
    let mut removed = Vec::new();
    let mut sync_warning: Option<String> = None;
    let record_name = format!("{}.render.json", q.name);
    for entry in [q.name.as_str(), record_name.as_str()] {
        match state.remove(entry) {
            Ok(true) => removed.push(entry.to_string()),
            // Already gone (concurrent delete): the goal state holds; only the render itself
            // must have existed, which was checked above.
            Ok(false) => {}
            Err(rightkit_fs::FsError::DirSyncFailed { path, source }) => {
                // The entry was unlinked; only making that durable failed.
                removed.push(entry.to_string());
                sync_warning = Some(format!("{}: {source}", path.display()));
            }
            Err(e) => return Err(delete_error(&renders.join(entry), e)),
        }
    }
    if removed.is_empty() {
        return Err(bad(format!("no render {:?} in this project", q.name)));
    }
    let mut out = json!({"status": "deleted", "removed": removed});
    if let Some(w) = sync_warning {
        out["sync_warning"] = json!(w);
    }
    Ok(out)
}
