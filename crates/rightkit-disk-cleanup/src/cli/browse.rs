//! The `find`, `browse` and `export` verbs over the newest saved scan or the engine's live index.

use std::path::PathBuf;

use rightkit_app_cli::args::{take_number, take_u64_option};
use rightkit_app_cli::paths::resolve_path;
use serde::Serialize;
use serde_json::{Value, json};

use super::history::{load_activity_projection, load_history};
use super::{CliFailure, require_empty, take_option};
use crate::export::{DashboardExport, SnapshotSummary};
use crate::find_answer;

/// What the app supplies to `find`, `browse` and `export`.
pub struct BrowseCli<'a, M> {
    /// The state folder.
    pub state: &'a dyn Fn() -> Result<PathBuf, String>,
    /// Asks the engine's live index; `None` when it does not answer.
    pub search: &'a dyn Fn(Value) -> Option<Value>,
    /// The monitor sample an export carries.
    pub monitor: &'a dyn Fn() -> M,
}

fn index_find<M>(
    app: &BrowseCli<'_, M>,
    arguments: &[String],
    offset: usize,
    limit: usize,
) -> Option<Value> {
    let params = find_answer::search_params(arguments, offset, limit)?;
    let answer = (app.search)(params)?;
    find_answer::file_answer(&answer, limit)
}

/// `command` is `find`, `browse` or `export`.
pub fn run<M: Serialize>(
    app: &BrowseCli<'_, M>,
    command: &str,
    mut arguments: Vec<String>,
) -> Result<Value, CliFailure> {
    let offset = take_number(&mut arguments, "--offset", 0)?;
    let limit = take_number(&mut arguments, "--limit", 100)?;
    crate::storage_browser::validate_page_bounds(offset, limit).map_err(|e| e.to_string())?;
    if command == "find"
        && let Some(output) = index_find(app, &arguments, offset, limit)
    {
        return Ok(output);
    }
    let requested_snapshot_id = if command == "export" {
        if arguments.len() > 1 {
            return Err("export accepts at most one snapshot ID".into());
        }
        arguments.pop()
    } else {
        None
    };
    let (history, diagnostics, notes, history_skips) = load_history(&(app.state)()?)?;
    let snapshot_index = if let Some(id) = requested_snapshot_id.as_deref() {
        history
            .iter()
            .position(|snapshot| snapshot.id == id)
            .ok_or("snapshot ID is not present in local history")?
    } else {
        history
            .len()
            .checked_sub(1)
            .ok_or("no saved scan; run scan <path> --save first")?
    };
    let snapshot = &history[snapshot_index];
    let report = &snapshot.report;
    let payload = match command {
        "find" => {
            let extension = take_option(&mut arguments, "--ext")?;
            let kind_text = take_option(&mut arguments, "--kind")?;
            let kind = match kind_text.as_deref() {
                None => None,
                Some("file") => Some(crate::EntryKind::File),
                Some("directory") => Some(crate::EntryKind::Directory),
                _ => return Err("kind must be file or directory".into()),
            };
            let min_size = take_u64_option(&mut arguments, "--min-size")?;
            let max_size = take_u64_option(&mut arguments, "--max-size")?;
            if arguments.len() != 1 || arguments[0].starts_with('-') {
                return Err("find requires one filename query".into());
            }
            let request = crate::storage_browser::SearchRequest {
                query: arguments.remove(0),
                kind,
                extension,
                min_size,
                max_size,
                offset,
                limit,
            };
            json!(crate::storage_browser::search(report, &request).map_err(|e| e.to_string())?)
        }
        "browse" => {
            let folder = take_option(&mut arguments, "--folder")?
                .map(|path| resolve_path(&path))
                .transpose()?;
            let inspect = take_option(&mut arguments, "--inspect")?
                .map(|path| resolve_path(&path))
                .transpose()?;
            let largest = take_option(&mut arguments, "--largest")?;
            require_empty(&arguments)?;
            if usize::from(folder.is_some())
                + usize::from(inspect.is_some())
                + usize::from(largest.is_some())
                > 1
            {
                return Err("choose one browse mode".into());
            }
            if let Some(path) = inspect {
                json!(
                    crate::storage_browser::inspect_path(report, &path)
                        .map_err(|e| e.to_string())?
                )
            } else if let Some(path) = folder {
                json!(
                    crate::storage_browser::drilldown_children(report, &path, offset, limit)
                        .map_err(|e| e.to_string())?
                )
            } else {
                if offset != 0 {
                    return Err("offset requires --folder".into());
                }
                match largest.as_deref().unwrap_or("folders") {
                    "files" => json!({
                        "items": crate::storage_browser::largest_files(report, limit)
                            .map_err(|e| e.to_string())?,
                        "limit": limit,
                        "incomplete": report.accounting.incomplete,
                    }),
                    "folders" => json!({
                        "items": crate::storage_browser::largest_folders(report, limit)
                            .map_err(|e| e.to_string())?,
                        "limit": limit,
                        "incomplete": report.accounting.incomplete,
                    }),
                    _ => return Err("largest must be files or folders".into()),
                }
            }
        }
        _ => {
            require_empty(&arguments)?;
            let folder_growth = snapshot_index.checked_sub(1).map(|previous| {
                crate::folder_growth::compare_folders(&history[previous], snapshot, limit)
            });
            let export = DashboardExport::from_snapshot(
                snapshot.clone(),
                history.iter().map(SnapshotSummary::from_snapshot).collect(),
                history_skips,
                load_activity_projection(&(app.state)()?, snapshot.created_at)?,
                folder_growth,
                (app.monitor)(),
            );
            return Ok(serde_json::to_value(export).map_err(|e| e.to_string())?);
        }
    };
    Ok(json!({
        "schema_version": 1,
        "operation": command,
        "snapshot_id": snapshot.id,
        "sampled_at": snapshot.created_at,
        "data": payload,
        "history_diagnostics": diagnostics,
        "capability_notes": notes,
    }))
}
