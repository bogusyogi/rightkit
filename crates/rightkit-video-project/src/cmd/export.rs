//! `export.fcpxml` / `export.otio`: the project's timeline as an interchange file in `renders/`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rightkit_timeline::SourceId;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::engine::bad;
use crate::{Access, Project, ProjectError};

#[derive(Deserialize)]
struct Params {
    name: Option<String>,
}

/// The `name` param, parsed before the project is opened.
fn requested_name(params: &Value) -> Result<Option<String>, ProjectError> {
    let q: Params =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    Ok(q.name)
}

fn sources_map(p: &Project) -> BTreeMap<SourceId, PathBuf> {
    p.meta
        .sources
        .iter()
        .map(|r| (r.id.clone(), p.source_path(r)))
        .collect()
}

fn would(command: &str, p: &Project, name: &str) -> Value {
    json!({
        "dry_run": true,
        "would": {
            "command": command,
            "out_dir": p.dir.join("renders").display().to_string(),
            "name": name,
        },
    })
}

/// `export.fcpxml {name?}`; the name defaults to the project's.
pub fn m_export_fcpxml(dir: &Path, params: &Value, dry_run: bool) -> Result<Value, ProjectError> {
    let name = requested_name(params)?;
    let p = Project::open(dir, Access::Read)?;
    let opts = rightkit_timeline::fcpxml::ExportOptions::new(
        name.unwrap_or_else(|| p.meta.name.clone()),
    );
    if dry_run {
        return Ok(would("export.fcpxml", &p, &opts.name));
    }
    let report = rightkit_timeline::fcpxml::export_fcpxml(
        p.timeline(),
        &sources_map(&p),
        &p.dir.join("renders"),
        &opts,
    )
    .map_err(|e| bad(e.to_string()))?;
    Ok(json!({
        "status": "exported",
        "fcpxml": report.fcpxml.display().to_string(),
        "srt": report.srt.map(|p| p.display().to_string()),
        "version": report.version,
        "video_clips": report.video_clips,
        "audio_clips": report.audio_clips,
        "caption_cues": report.caption_cues,
        "duration": report.duration,
        "unsupported": report.unsupported.iter().map(|u| format!("{u:?}")).collect::<Vec<_>>(),
    }))
}

/// `export.otio {name?}`; the name defaults to the project's.
pub fn m_export_otio(dir: &Path, params: &Value, dry_run: bool) -> Result<Value, ProjectError> {
    let name = requested_name(params)?;
    let p = Project::open(dir, Access::Read)?;
    let opts = rightkit_timeline::otio::ExportOptions::new(
        name.unwrap_or_else(|| p.meta.name.clone()),
    );
    if dry_run {
        return Ok(would("export.otio", &p, &opts.name));
    }
    let report = rightkit_timeline::otio::export_otio(
        p.timeline(),
        &sources_map(&p),
        &p.dir.join("renders"),
        &opts,
    )
    .map_err(|e| bad(e.to_string()))?;
    Ok(json!({
        "status": "exported",
        "otio": report.otio.map(|p| p.display().to_string()),
        "video_clips": report.video_clips,
        "audio_clips": report.audio_clips,
        "markers": report.markers,
        "unsupported": report.unsupported.iter().map(|u| format!("{u:?}")).collect::<Vec<_>>(),
    }))
}
