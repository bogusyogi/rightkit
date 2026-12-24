//! A generated source (a shot manifest with its movie and still artifacts) into clips.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use rightkit_media_gen_client::generated_source::{
    generated_source_from_records, import_generated_source, ImportedGeneratedSource,
};
use rightkit_media_gen_client::ImportRecord;
use rightkit_timeline::{Action, Fps, Ticks, VideoClip};
use rightkit_video_project::place::{bounded_source_end, short_hash, still_clip};
use rightkit_video_project::probe::probe_file;
use rightkit_video_project::source::register_in_place;
use rightkit_video_project::{Access, MediaTools, Project, ProjectError};
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::host::Host;

/// The generated source an engine result carries, recorded in the project.
pub(crate) fn records_source(
    dir: &Path,
    records: &[ImportRecord],
) -> Result<Option<ImportedGeneratedSource>> {
    generated_source_from_records(dir, records).map_err(write_error)
}

/// A record that cannot be written is the project's I/O failure, not the engine's.
pub(crate) fn write_error(e: rightkit_media_gen_client::Error) -> Error {
    match e {
        rightkit_media_gen_client::Error::Io { path, source } => {
            ProjectError::io(format!("writing {}", path.display()), source).into()
        }
        other => other.into(),
    }
}

/// Where a clip of one generated shot lands: the id is the same on every import of that shot.
pub(crate) fn shot_clip_id(job_id: &str, shot_id: &str) -> String {
    format!("gen-src-{}", short_hash(&[job_id, shot_id], 20))
}

/// Imports a generated-source manifest and places its shot ranges as deterministic,
/// independently editable clips. Artifact copies and the full manifest are durably recorded
/// before project timeline edits begin, so a restart can safely finish placement by invoking
/// this again.
pub fn import_generated_manifest(
    host: &Host<'_>,
    dir: &Path,
    manifest_path: &Path,
    source_override: Option<&Path>,
) -> Result<Value> {
    let opened = Project::open(dir, Access::Read)?;
    let project_dir = opened.dir.clone();
    drop(opened);

    let imported = import_generated_source(&project_dir, manifest_path, source_override)?;
    let tools = (host.tools)()?;
    let mut project = Project::open(&project_dir, Access::Write)?;
    place_generated(&mut project, &tools, host.tracks.video, &imported)
}

pub(crate) fn place_generated(
    project: &mut Project,
    tools: &MediaTools,
    video_track: &str,
    imported: &ImportedGeneratedSource,
) -> Result<Value> {
    let source_fps = Fps::new(imported.manifest.fps.num, imported.manifest.fps.den)
        .map_err(|e| Error::bad(e.to_string()))?;
    let artifacts: BTreeMap<_, _> = imported
        .artifacts
        .iter()
        .map(|a| (a.artifact_id.as_str(), a))
        .collect();
    let mut actions = Vec::new();
    let mut clips = Vec::new();
    for shot in &imported.manifest.shots {
        let artifact = artifacts
            .get(shot.artifact_id.as_str())
            .ok_or_else(|| Error::bad(format!("shot {} refers to missing artifact", shot.id)))?;
        let clip_id = shot_clip_id(&imported.manifest.job_id, &shot.id);
        if project.timeline().find_video_clip(&clip_id).is_some() {
            clips.push(json!({"shot_id": shot.id, "clip_id": clip_id, "added": false}));
            continue;
        }
        let clip = if artifact.role == "hero" {
            if shot.source_start_frame != 0 {
                return Err(Error::bad(format!(
                    "still shot {} must start at source frame zero",
                    shot.id
                )));
            }
            let frames = i64::try_from(shot.end_frame - shot.start_frame)
                .map_err(|_| Error::bad("shot frame range is too large"))?;
            let name = format!(
                "generated-still-{}-{frames}f.mp4",
                short_hash(&[&artifact.blake3], 16)
            );
            still_clip(
                project,
                tools,
                &artifact.media_rel,
                &name,
                frames,
                &clip_id,
                &Arc::new(AtomicBool::new(false)),
            )?
        } else {
            let source =
                register_in_place(project, tools, &artifact.media_rel, Some(&artifact.blake3))?;
            if source.info.video.is_none() {
                return Err(Error::bad(format!(
                    "movie artifact {} has no video stream",
                    artifact.artifact_id
                )));
            }
            // Existing project sources don't carry FPS in timeline metadata, so
            // registration reports `None` on retry. Re-probe verified media to
            // keep the bounded final-frame duration check evidence-based.
            let media_fps = match source.fps {
                Some(fps) => Some(fps),
                None => probe_file(tools, &project.dir.join(&artifact.media_rel))?.fps,
            };
            let source_start = i64::try_from(shot.source_start_frame)
                .map_err(|_| Error::bad("source frame offset is too large"))?;
            let span = i64::try_from(shot.end_frame - shot.start_frame)
                .map_err(|_| Error::bad("shot frame range is too large"))?;
            let source_end = source_start
                .checked_add(span)
                .ok_or_else(|| Error::bad("source frame range overflow"))?;
            let source_out: Ticks = bounded_source_end(
                source_fps.frame_to_ticks(source_end),
                source.info.duration,
                media_fps,
                source_fps,
            )
            .ok_or_else(|| {
                Error::bad(format!(
                    "shot {} source range exceeds movie duration",
                    shot.id
                ))
            })?;
            VideoClip {
                id: clip_id.clone(),
                source: source.info.id,
                source_in: source_fps.frame_to_ticks(source_start),
                source_out,
            }
        };
        actions.push(Action::InsertClip {
            track_id: video_track.into(),
            index: project
                .timeline()
                .video_tracks
                .iter()
                .find(|t| t.id == video_track)
                .map_or(0, |t| t.clips.len())
                + actions.len(),
            clip,
        });
        clips.push(json!({"shot_id": shot.id, "clip_id": clip_id, "added": true}));
    }
    if !actions.is_empty() {
        project.edit(Action::Batch { actions })?;
    }
    Ok(json!({
        "status": "imported",
        "job_id": imported.manifest.job_id,
        "manifest_sha256": imported.manifest_sha256,
        "metadata_path": format!("imports/generated-source-{}.json", imported.manifest.job_id),
        "artifacts": imported.artifacts,
        "clips": clips,
        "revision": project.revision_summary(),
    }))
}
