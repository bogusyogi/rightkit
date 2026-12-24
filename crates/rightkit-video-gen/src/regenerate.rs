//! Regenerating one shot of a generated source: the saved regeneration metadata owns the prompt
//! and controls, the new result must prove the same identities, and the clip is swapped in place.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use rightkit_media_gen_client::generated_source::{
    manifest_sha256, record_path, save_record, verify_generated_source_binding, GeneratedShot,
    ImportedGeneratedArtifact, ImportedGeneratedSource,
};
use rightkit_media_gen_client::{GenerateSpec, MediaKind, RequestEntry};
use rightkit_timeline::{Action, Fps, VideoClip};
use rightkit_video_project::place::{bounded_source_end, short_hash};
use rightkit_video_project::probe::probe_file;
use rightkit_video_project::source::register_in_place;
use rightkit_video_project::{Access, Project};
use serde_json::{json, Map, Value};

use crate::error::{Error, Result};
use crate::generated::{records_source, shot_clip_id, write_error};
use crate::host::{valid_id, Host};

/// Placement intent mode of a regeneration request: recovery leaves its result for this command.
const INTENT_MODE: &str = "regenerate";

/// Parameters every regeneration request carries. Requests journaled without an intent are
/// recognised by them.
const IDENTITY_KEYS: [&str; 3] = ["shot_id", "source_frame_count", "shot_start_frame"];

pub(crate) fn is_regeneration(entry: &RequestEntry) -> bool {
    match &entry.place {
        Some(intent) => intent["mode"] == INTENT_MODE,
        None => IDENTITY_KEYS.iter().all(|k| entry.params.get(k).is_some()),
    }
}

/// Saved source and worker identity a regeneration may not change.
const PROTECTED: &[&str] = &[
    "source",
    "source_path",
    "source_sha256",
    "recipe",
    "recipe_sha256",
    "recipe_version",
    "mechanism",
    "mechanism_json",
    "mechanism_sha256",
    "worker_version",
    "blender_version",
    "shot_id",
    "source_frame_count",
    "shot_start_frame",
    "fps",
];
const ALLOWED: &[&str] = &[
    "prompt",
    "frame_count",
    "camera",
    "width",
    "height",
    "samples",
    "device",
    "transparent",
    "material_recipe",
    "env",
];
const CAMERA: &[&str] = &["lens_mm", "azimuth_deg", "elevation_deg", "distance_scale"];

fn apply_overrides(saved: &mut Value, overrides: &Map<String, Value>) -> Result<()> {
    let saved_object = saved
        .as_object_mut()
        .ok_or_else(|| Error::bad("shot regen.params must be a JSON object"))?;
    for (key, value) in overrides {
        if PROTECTED.contains(&key.as_str()) {
            return Err(Error::bad(format!(
                "regen override {key} is protected by saved source/worker identity"
            )));
        }
        if !ALLOWED.contains(&key.as_str()) {
            return Err(Error::bad(format!("unsupported regen override {key}")));
        }
        if key == "camera" {
            let controls = value
                .as_object()
                .ok_or_else(|| Error::bad("regen override camera must be an object"))?;
            if controls
                .keys()
                .any(|control| !CAMERA.contains(&control.as_str()))
            {
                return Err(Error::bad("camera override supports lens_mm, azimuth_deg, elevation_deg & distance_scale only"));
            }
            let camera = saved_object.entry("camera").or_insert_with(|| json!({}));
            let camera = camera
                .as_object_mut()
                .ok_or_else(|| Error::bad("saved regen camera controls are not an object"))?;
            for (control, setting) in controls {
                camera.insert(control.clone(), setting.clone());
            }
        } else {
            saved_object.insert(key.clone(), value.clone());
        }
    }
    Ok(())
}

/// The one-shot request for a saved shot and what its result must confirm.
struct Plan {
    prompt: String,
    params: Value,
    frame_count: u64,
    source_frame_count: u64,
    shot_start_frame: u64,
    source_path: PathBuf,
    mechanism_sha256: Option<String>,
}

fn plan(
    saved: &ImportedGeneratedSource,
    old_shot: &GeneratedShot,
    source_path: &Path,
    overrides: &Value,
) -> Result<Plan> {
    let shot_id = old_shot.id.as_str();
    // Regen metadata owns the prompt and camera/recipe controls. Refuse to
    // invent one when the saved recipe did not record it.
    let mut params = old_shot.regen.params.clone();
    if let Some(overrides) = overrides.as_object() {
        apply_overrides(&mut params, overrides)?;
    }
    let prompt = params
        .get("prompt")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| Error::bad(format!("shot {shot_id} regen.params has no saved prompt")))?
        .to_string();
    let object = params
        .as_object_mut()
        .ok_or_else(|| Error::bad("shot regen.params must be a JSON object"))?;
    let frame_count = match overrides.get("frame_count") {
        Some(value) => value
            .as_u64()
            .filter(|frames| (1..=1200).contains(frames))
            .ok_or_else(|| {
                Error::bad("regen override frame_count must be an integer from 1 through 1200")
            })?,
        None => old_shot.end_frame - old_shot.start_frame,
    };
    if !(1..=1200).contains(&frame_count) {
        return Err(Error::bad(
            "saved shot duration must be from 1 through 1200 frames",
        ));
    }
    let default_source_frame_count = saved
        .manifest
        .shots
        .iter()
        .map(|shot| shot.end_frame)
        .max()
        .ok_or_else(|| Error::bad("generated-source manifest has no shots"))?;
    let source_frame_count = object
        .get("source_frame_count")
        .and_then(Value::as_u64)
        .unwrap_or(default_source_frame_count);
    let shot_start_frame = object
        .get("shot_start_frame")
        .and_then(Value::as_u64)
        .unwrap_or(old_shot.source_start_frame);
    object.insert("source_frame_count".into(), json!(source_frame_count));
    object.insert("shot_start_frame".into(), json!(shot_start_frame));
    object.remove("source");
    let source_path = source_path
        .canonicalize()
        .map_err(|e| Error::bad(format!("cannot resolve generated-source binding: {e}")))?;
    object.insert("source_path".into(), json!(source_path.to_string_lossy()));
    object.insert("shot_id".into(), json!(shot_id));
    object.insert("frame_count".into(), json!(frame_count));
    let mechanism_sha256 = if object.contains_key("mechanism_json") {
        Some(
            object
                .get("mechanism_sha256")
                .and_then(Value::as_str)
                .filter(|value| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()))
                .ok_or_else(|| {
                    Error::bad(format!(
                        "shot {shot_id} regen.params with mechanism_json must record mechanism_sha256"
                    ))
                })?
                .to_ascii_lowercase(),
        )
    } else {
        object
            .get("mechanism_sha256")
            .and_then(Value::as_str)
            .map(str::to_ascii_lowercase)
    };
    let manifest = &saved.manifest;
    object.insert("source_sha256".into(), json!(manifest.source.sha256));
    object.insert("recipe_sha256".into(), json!(manifest.recipe.sha256));
    if let Some(hash) = &mechanism_sha256 {
        object.insert("mechanism_sha256".into(), json!(hash));
    }
    object.insert("worker_version".into(), json!(manifest.worker_version));
    object.insert("blender_version".into(), json!(manifest.blender_version));
    object.insert("recipe_version".into(), json!(manifest.recipe.version));
    Ok(Plan {
        prompt,
        params,
        frame_count,
        source_frame_count,
        shot_start_frame,
        source_path,
        mechanism_sha256,
    })
}

/// The regenerated shot and its movie, once every identity is confirmed.
fn verify(
    plan: &Plan,
    saved: &ImportedGeneratedSource,
    replacement: &ImportedGeneratedSource,
    shot_id: &str,
) -> Result<(GeneratedShot, ImportedGeneratedArtifact)> {
    let failed = |message: &str| Error::new("import_failed", message);
    let old = &saved.manifest;
    let new = &replacement.manifest;
    if new.source.sha256 != old.source.sha256
        || new.recipe.id != old.recipe.id
        || new.recipe.sha256 != old.recipe.sha256
        || new.recipe.version != old.recipe.version
        || new.worker_version != old.worker_version
        || new.blender_version != old.blender_version
        || new.fps != old.fps
    {
        return Err(failed(
            "regeneration output identity differs from saved source, recipe, worker or FPS",
        ));
    }
    if new.shots.len() != 1 {
        return Err(failed("one-shot regeneration must return exactly one shot"));
    }
    let shot = new.shots[0].clone();
    if shot.id != shot_id
        || shot.source_start_frame != 0
        || shot.end_frame - shot.start_frame != plan.frame_count
    {
        return Err(failed(
            "regeneration did not return the selected one-shot duration",
        ));
    }
    if shot.source_sha256 != old.source.sha256 {
        return Err(failed(
            "regenerated shot source identity differs from saved source",
        ));
    }
    let number = |key: &str| shot.regen.params.get(key).and_then(Value::as_u64);
    let text = |key: &str| shot.regen.params.get(key).and_then(Value::as_str);
    let output_source = text("source_path").and_then(|path| Path::new(path).canonicalize().ok());
    if text("shot_id") != Some(shot_id)
        || text("prompt") != Some(plan.prompt.as_str())
        || number("frame_count") != Some(plan.frame_count)
        || number("source_frame_count") != Some(plan.source_frame_count)
        || number("shot_start_frame") != Some(plan.shot_start_frame)
        || output_source.as_ref() != Some(&plan.source_path)
    {
        return Err(failed(
            "regenerated shot does not confirm selected shot, duration, source or saved prompt",
        ));
    }
    for (key, expected) in [
        ("source_sha256", old.source.sha256.as_str()),
        ("recipe_sha256", old.recipe.sha256.as_str()),
        ("worker_version", old.worker_version.as_str()),
        ("blender_version", old.blender_version.as_str()),
        ("recipe_version", old.recipe.version.as_str()),
    ] {
        if text(key) != Some(expected) {
            return Err(Error::new(
                "import_failed",
                format!("regenerated shot does not confirm {key} identity"),
            ));
        }
    }
    if let Some(expected) = plan.mechanism_sha256.as_deref() {
        if text("mechanism_sha256") != Some(expected) {
            return Err(failed(
                "regenerated shot does not confirm mechanism_sha256 identity",
            ));
        }
    }
    let artifact = replacement
        .artifacts
        .iter()
        .find(|a| a.artifact_id == shot.artifact_id)
        .ok_or_else(|| failed("regeneration result is missing the shot artifact"))?
        .clone();
    if artifact.role != "movie" {
        return Err(failed("regeneration result must contain a movie artifact"));
    }
    Ok((shot, artifact))
}

/// Regenerates `shot_id` of generated source `job_id` in the project at `dir`.
/// `params`: `{dir, job_id, shot_id, source?, overrides?, request_id?, poll_ms?}`.
pub fn regenerate(host: &Host<'_>, params: &Value) -> Result<Value> {
    let dir = params["dir"]
        .as_str()
        .ok_or_else(|| Error::bad("missing param: dir"))?;
    let job_id = params["job_id"]
        .as_str()
        .ok_or_else(|| Error::bad("missing param: job_id"))?;
    let shot_id = params["shot_id"]
        .as_str()
        .ok_or_else(|| Error::bad("missing param: shot_id"))?;
    if !valid_id(job_id) || !valid_id(shot_id) {
        return Err(Error::bad("invalid generated-source job_id or shot_id"));
    }
    if !params["overrides"].is_null() && !params["overrides"].is_object() {
        return Err(Error::bad("overrides must be a JSON object"));
    }
    let project = Project::open(Path::new(dir), Access::Read)?;
    let project_dir = project.dir.clone();
    drop(project);
    let metadata_path = record_path(&project_dir, job_id);
    let mut saved: ImportedGeneratedSource =
        serde_json::from_slice(&std::fs::read(&metadata_path).map_err(|e| {
            Error::new(
                "not_found",
                format!("generated source metadata unavailable: {e}"),
            )
        })?)
        .map_err(|e| Error::new("journal_corrupt", e.to_string()))?;
    let slot = saved
        .manifest
        .shots
        .iter()
        .position(|shot| shot.id == shot_id)
        .ok_or_else(|| {
            Error::new(
                "not_found",
                format!("unknown generated-source shot {shot_id}"),
            )
        })?;
    let old_shot = saved.manifest.shots[slot].clone();
    let source_path = params["source"]
        .as_str()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(&saved.source_binding_path));
    verify_generated_source_binding(&source_path, &saved.manifest.source.sha256)?;
    let plan = plan(&saved, &old_shot, &source_path, &params["overrides"])?;

    let fingerprint = serde_json::to_string(&plan.params)
        .map_err(|e| Error::bad(format!("cannot fingerprint regeneration parameters: {e}")))?;
    let request_id = params["request_id"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| format!("regen-{}", short_hash(&[job_id, shot_id, &fingerprint], 24)));
    if !valid_id(&request_id) {
        return Err(Error::bad("request_id: use letters, digits, '-' or '_'"));
    }
    let spec = GenerateSpec {
        kind: MediaKind::Video,
        provider: old_shot.regen.provider.clone(),
        model: old_shot.regen.model.clone(),
        prompt: plan.prompt.clone(),
        params: plan.params.clone(),
    };
    let engine = (host.engine)()?;
    let tools = (host.tools)()?;
    let orch = host.orchestrator(&project_dir, &engine, &host.sink);
    orch.ensure_ready()?;
    let submission = orch.submit_placed(
        &spec,
        Some(&request_id),
        Some(json!({"mode": INTENT_MODE, "job_id": job_id, "shot_id": shot_id})),
    )?;
    let job = orch.wait(
        &request_id,
        &host.wait_options(
            params["poll_ms"].as_u64(),
            &Arc::new(AtomicBool::new(false)),
        ),
    )?;
    if job.status != "complete" {
        return Err(Error::new(
            "job_failed",
            format!(
                "{} regeneration job {}: {}",
                host.engine_name, job.status, job.error
            ),
        ));
    }
    let records = orch.import_unacked(&request_id)?;
    let replacement = records_source(&project_dir, &records)?.ok_or_else(|| {
        Error::new(
            "import_failed",
            "regeneration result lacks generated_source metadata",
        )
    })?;
    let (new_shot, new_artifact) = verify(&plan, &saved, &replacement, shot_id)?;

    let mut project = Project::open(&project_dir, Access::Write)?;
    let source = register_in_place(
        &mut project,
        &tools,
        &new_artifact.media_rel,
        Some(&new_artifact.blake3),
    )?;
    let media_fps = match source.fps {
        Some(fps) => Some(fps),
        None => probe_file(&tools, &project.dir.join(&new_artifact.media_rel))?.fps,
    };
    let fps = Fps::new(replacement.manifest.fps.num, replacement.manifest.fps.den)
        .map_err(|e| Error::bad(e.to_string()))?;
    let start = i64::try_from(new_shot.source_start_frame)
        .map_err(|_| Error::bad("source frame offset too large"))?;
    let span = i64::try_from(new_shot.end_frame - new_shot.start_frame)
        .map_err(|_| Error::bad("shot frame range too large"))?;
    let source_end = start
        .checked_add(span)
        .ok_or_else(|| Error::bad("source frame range overflow"))?;
    let source_out = bounded_source_end(
        fps.frame_to_ticks(source_end),
        source.info.duration,
        media_fps,
        fps,
    )
    .ok_or_else(|| {
        Error::new(
            "import_failed",
            "regenerated shot range exceeds verified movie duration",
        )
    })?;
    let clip_id = shot_clip_id(job_id, shot_id);
    let (track_i, clip_i) = project
        .timeline()
        .find_video_clip(&clip_id)
        .ok_or_else(|| {
            Error::new(
                "not_found",
                "original generated-source clip is no longer on the timeline",
            )
        })?;
    let track_id = project.timeline().video_tracks[track_i].id.clone();
    let replacement_clip = VideoClip {
        id: clip_id.clone(),
        source: source.info.id,
        source_in: fps.frame_to_ticks(start),
        source_out,
    };
    let current_clip = &project.timeline().video_tracks[track_i].clips[clip_i];
    let already_replaced = current_clip.source == replacement_clip.source
        && current_clip.source_in == replacement_clip.source_in
        && current_clip.source_out == replacement_clip.source_out;
    if !already_replaced {
        project.edit(Action::Batch {
            actions: vec![
                Action::RemoveClip {
                    clip_id: clip_id.clone(),
                },
                Action::InsertClip {
                    track_id,
                    index: clip_i,
                    clip: replacement_clip,
                },
            ],
        })?;
    }

    let new_artifact_id = format!("{}-{}", submission.job_id, new_artifact.artifact_id);
    saved.artifacts.push(ImportedGeneratedArtifact {
        artifact_id: new_artifact_id.clone(),
        ..new_artifact
    });
    let old_start = saved.manifest.shots[slot].start_frame;
    let mut replacement_shot = new_shot;
    replacement_shot.id = shot_id.to_string();
    replacement_shot.artifact_id = new_artifact_id.clone();
    replacement_shot.regen.params = plan.params;
    saved.manifest.shots[slot] = replacement_shot;
    saved.source_binding_path = plan.source_path.to_string_lossy().into_owned();
    let mut cursor = 0u64;
    for (i, shot) in saved.manifest.shots.iter_mut().enumerate() {
        let frames = shot.end_frame - shot.start_frame;
        if i == slot {
            shot.start_frame = old_start;
            shot.end_frame = old_start + frames;
        } else if shot.start_frame >= old_start {
            shot.start_frame = cursor;
            shot.end_frame = cursor + frames;
        }
        cursor = shot.end_frame;
    }
    saved.manifest_sha256 = manifest_sha256(&saved.manifest)?;
    save_record(&project_dir, &saved).map_err(write_error)?;
    orch.ack_imports(records)?;
    let _ = orch.flush_acks();
    let mut out = json!({"status": "regenerated", "request_id": request_id,
        "shot_id": shot_id, "clip_id": clip_id, "replaced_artifact_id": old_shot.artifact_id,
        "artifact_id": new_artifact_id, "timeline_revision": project.revision_summary()});
    out[format!("{}_job_id", host.engine_id)] = json!(submission.job_id);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_media_gen_client::RequestState;

    fn entry(place: Option<Value>, params: Value) -> RequestEntry {
        RequestEntry {
            request_id: "r".into(),
            kind: MediaKind::Video,
            provider: "p".into(),
            model: "m".into(),
            prompt: "x".into(),
            params,
            state: RequestState::Submitted,
            job_id: Some("job-1".into()),
            error: None,
            created_at: 0,
            place,
        }
    }

    // Recovery must not append a regenerated shot as if it were a new film.
    #[test]
    fn a_regeneration_is_recognised_with_and_without_a_journaled_intent() {
        let shot = json!({"shot_id": "s1", "source_frame_count": 48, "shot_start_frame": 0});
        assert!(is_regeneration(&entry(None, shot)));
        assert!(is_regeneration(&entry(
            Some(json!({"mode": "regenerate"})),
            json!({})
        )));
        assert!(!is_regeneration(&entry(None, json!({"frame_count": 48}))));
        assert!(!is_regeneration(&entry(
            Some(json!({"mode": "append"})),
            json!({})
        )));
    }

    #[test]
    fn a_protected_identity_cannot_be_overridden() {
        let mut saved = json!({"prompt": "a", "camera": {"lens_mm": 50}});
        let overrides = json!({"source_sha256": "0"});
        assert!(apply_overrides(&mut saved, overrides.as_object().unwrap()).is_err());
        let overrides = json!({"camera": {"azimuth_deg": 10}});
        apply_overrides(&mut saved, overrides.as_object().unwrap()).unwrap();
        assert_eq!(saved["camera"], json!({"lens_mm": 50, "azimuth_deg": 10}));
    }
}
