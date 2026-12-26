//! One request: submit with its placement journaled, wait, import, place, acknowledge.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use rightkit_media_gen_client::{GenerateSpec, MediaKind};
use rightkit_video_project::place::{self, PlaceArgs, PlaceMode};
use rightkit_video_project::source::register_in_place;
use rightkit_video_project::{Access, Project};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::generated::{place_generated, records_source};
use crate::host::{asset, clip_key, is_still, source_json, valid_id, Host};
use crate::recover::spend_placement;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerateInput {
    pub provider: String,
    pub model: String,
    pub prompt: String,
    #[serde(default)]
    pub params: Option<Value>,
    #[serde(default)]
    pub request_id: Option<String>,
    /// Still length for a placed image.
    #[serde(default)]
    pub duration_s: Option<f64>,
    /// Output start in seconds: narration start (default: linked clip start,
    /// else timeline end), music bed start (default 0), or the B-roll range
    /// start (required for `broll` mode).
    #[serde(default)]
    pub start_s: Option<f64>,
    /// Video clip a placed narration follows (ducks the audio under it).
    #[serde(default)]
    pub link_clip: Option<String>,
    #[serde(default)]
    pub duck_db: Option<f64>,
    /// Placement override: append | broll | narration | music. Defaults to the
    /// kind's natural placement.
    #[serde(default)]
    pub place_mode: Option<String>,
    /// B-roll mode: output range end (seconds) to cover. Defaults to `start_s`
    /// plus the asset duration; the covered length is capped at the video track end and at
    /// the asset's own length, so programme duration never changes.
    #[serde(default)]
    pub end_s: Option<f64>,
    /// Music bed: level under the mix in dB.
    #[serde(default)]
    pub gain_db: Option<f64>,
    #[serde(default)]
    pub poll_ms: Option<u64>,
}

#[derive(Debug)]
pub struct GenerateReq {
    pub dir: PathBuf,
    pub kind: RequestedKind,
    pub input: GenerateInput,
    pub place: bool,
}

/// Requested asset kinds and the engine `generate <kind>` they map to.
/// Real media kinds retain their provider routing; `broll` and `narration`
/// are placement aliases for video and voice respectively.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestedKind {
    Image,
    Video,
    Broll,
    Voice,
    Narration,
    Music,
    Sfx,
    Avatar,
    Upscale,
    Lipsync,
}

impl RequestedKind {
    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "image" => Ok(Self::Image),
            "video" => Ok(Self::Video),
            "broll" | "b_roll" | "b-roll" => Ok(Self::Broll),
            "voice" => Ok(Self::Voice),
            "narration" => Ok(Self::Narration),
            "music" | "audio" => Ok(Self::Music),
            "sfx" => Ok(Self::Sfx),
            "avatar" => Ok(Self::Avatar),
            "upscale" => Ok(Self::Upscale),
            "lipsync" => Ok(Self::Lipsync),
            o => Err(Error::bad(format!(
                "unknown kind {o:?}: expected image, video, broll, voice, narration, music, sfx, avatar, upscale or lipsync"
            ))),
        }
    }

    fn engine_kind(self) -> MediaKind {
        match self {
            Self::Image => MediaKind::Image,
            Self::Video | Self::Broll => MediaKind::Video,
            Self::Voice | Self::Narration => MediaKind::Voice,
            Self::Music => MediaKind::Music,
            Self::Sfx => MediaKind::Sfx,
            Self::Avatar => MediaKind::Avatar,
            Self::Upscale => MediaKind::Upscale,
            Self::Lipsync => MediaKind::Lipsync,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::Broll => "broll",
            Self::Voice => "voice",
            Self::Narration => "narration",
            Self::Music => "music",
            Self::Sfx => "sfx",
            Self::Avatar => "avatar",
            Self::Upscale => "upscale",
            Self::Lipsync => "lipsync",
        }
    }

    /// Placement used when the caller gave no explicit mode.
    fn default_place_mode(self) -> PlaceMode {
        match self {
            Self::Image | Self::Video | Self::Avatar | Self::Upscale | Self::Lipsync => {
                PlaceMode::Append
            }
            Self::Broll => PlaceMode::Broll,
            Self::Voice | Self::Narration => PlaceMode::Narration,
            Self::Music | Self::Sfx => PlaceMode::Music,
        }
    }
}

impl GenerateReq {
    pub fn from_params(p: &Value) -> Result<Self> {
        let dir = p["dir"]
            .as_str()
            .ok_or_else(|| Error::bad("missing param: dir"))?;
        let kind = p["kind"]
            .as_str()
            .ok_or_else(|| Error::bad("missing param: kind"))?;
        let input = p
            .get("input")
            .cloned()
            .ok_or_else(|| Error::bad("missing param: input"))?;
        let input: GenerateInput = serde_json::from_value(input)
            .map_err(|e| Error::bad(format!("invalid generate input: {e}")))?;
        Ok(Self {
            dir: dir.into(),
            kind: RequestedKind::parse(kind)?,
            input,
            place: p["place"].as_bool().unwrap_or(false),
        })
    }
}

/// The same failure, naming the request that was already submitted.
fn with_request_id(e: Error, engine_id: &str, rid: &str) -> Error {
    Error::new(
        &e.code(engine_id),
        format!(
            "{e} (request_id {rid}: repeat the call with this request_id, or it is bought again)"
        ),
    )
}

/// Refuses placement arguments that fail [`place::place`] whatever the engine returns.
fn check_placement(
    project: &Project,
    video_track: &str,
    kind: RequestedKind,
    input: &GenerateInput,
) -> Result<()> {
    let mode = match &input.place_mode {
        Some(m) => PlaceMode::parse(m)?,
        None => kind.default_place_mode(),
    };
    let visual = matches!(mode, PlaceMode::Append | PlaceMode::Broll);
    match kind.engine_kind() {
        MediaKind::Voice if visual => {
            return Err(Error::bad("audio is placed as narration or music"));
        }
        MediaKind::Image if !visual => {
            return Err(Error::bad("an image is placed with append or broll"));
        }
        _ => {}
    }
    if matches!(mode, PlaceMode::Append) {
        return Ok(());
    }
    if input.start_s.is_some_and(|s| !(s >= 0.0 && s.is_finite())) {
        return Err(Error::bad("start_s must be >= 0"));
    }
    let timeline = project.timeline();
    if matches!(mode, PlaceMode::Narration) && input.start_s.is_none() {
        if let Some(clip) = &input.link_clip {
            if timeline.find_video_clip(clip).is_none() {
                return Err(Error::bad(format!("unknown clip to link: {clip}")));
            }
        }
    }
    if !matches!(mode, PlaceMode::Broll) {
        return Ok(());
    }
    let Some(start_s) = input.start_s else {
        return Err(Error::bad("broll placement needs start_s"));
    };
    let frame = |s: f64| timeline.fps.ticks_to_frame(place::secs_to_ticks(s));
    let track_end = timeline
        .video_tracks
        .iter()
        .find(|t| t.id == video_track)
        .and_then(|t| timeline.placements(t).pop())
        .map_or(0, |p| p.start_frame + p.frames);
    if frame(start_s) >= track_end {
        return Err(Error::bad(format!(
            "broll start {start_s}s is past the end of {video_track}"
        )));
    }
    if input.end_s.is_some_and(|e| frame(e) <= frame(start_s)) {
        return Err(Error::bad("broll range end must be after its start"));
    }
    Ok(())
}

/// Registry key a host registers a running `generate` under, so [`crate::cancel_request`] stops
/// its wait.
pub fn generate_job(request_id: &str) -> String {
    format!("generate-{request_id}")
}

pub fn generate(
    host: &Host<'_>,
    req: GenerateReq,
    dry_run: bool,
    cancel: &Arc<AtomicBool>,
) -> Result<Value> {
    let GenerateReq {
        dir,
        kind,
        input,
        place,
    } = req;
    if input.prompt.trim().is_empty() {
        return Err(Error::bad("prompt must not be empty"));
    }
    if let Some(d) = input.duration_s {
        if !(d > 0.0 && d <= 600.0) {
            return Err(Error::bad("duration_s must be in (0, 600]"));
        }
    }
    if let Some(r) = &input.request_id {
        if !valid_id(r) {
            return Err(Error::bad("request_id: use letters, digits, '-' or '_'"));
        }
    }
    let project = Project::open(&dir, Access::Read)?;
    let dir = project.dir.clone();
    // A placement that can never work is refused before the asset is bought.
    if place {
        check_placement(&project, host.tracks.video, kind, &input)?;
    }
    drop(project);
    let spec = GenerateSpec {
        kind: kind.engine_kind(),
        provider: input.provider.clone(),
        model: input.model.clone(),
        prompt: input.prompt.clone(),
        params: input.params.clone().unwrap_or_else(|| json!({})),
    };
    let engine = (host.engine)()?;
    if dry_run {
        return Ok(json!({"dry_run": true, "would": {
            "command": "generate", "kind": kind.as_str(), "engine_kind": spec.kind.as_str(),
            "provider": spec.provider, "model": spec.model, "place": place,
            "place_mode": input.place_mode, "request_id": input.request_id,
            "engine_path": engine}}));
    }
    // Resolve the placement before submitting, so the intent is journaled with the
    // request and a restart can place the asset without the original call.
    let planned = if place {
        let mode = match &input.place_mode {
            Some(m) => PlaceMode::parse(m)?,
            None => kind.default_place_mode(),
        };
        let intent = json!({"mode": mode.as_str(), "still_s": input.duration_s,
            "start_s": input.start_s, "end_s": input.end_s, "link_clip": input.link_clip,
            "duck_db": input.duck_db, "gain_db": input.gain_db});
        Some((mode, intent))
    } else {
        None
    };
    let tools = (host.tools)()?;
    let orch = host.orchestrator(&dir, &engine, &host.sink);
    orch.ensure_ready()?;
    let sub = orch.submit_placed(
        &spec,
        input.request_id.as_deref(),
        planned.as_ref().map(|(_, intent)| intent.clone()),
    )?;
    let rid = sub.request_id.clone();
    // A caller that named no request_id gets a new one on a repeat and pays again, unless it is told this one.
    let paid = |e: Error| with_request_id(e, host.engine_id, &rid);
    let job = orch
        .wait(&rid, &host.wait_options(input.poll_ms, cancel))
        .map_err(|e| paid(e.into()))?;
    if job.status != "complete" {
        let code = if job.status == "cancelled" {
            "cancelled"
        } else {
            "job_failed"
        };
        return Err(Error::new(
            code,
            format!("{} job {}: {}", host.engine_name, job.status, job.error),
        ));
    }
    let records = orch.import_unacked(&rid).map_err(|e| paid(e.into()))?;
    orch.record_cost(&sub.job_id, job.est_usd, job.actual_usd)
        .map_err(|e| paid(e.into()))?;
    if records.is_empty() {
        return Err(Error::new(
            "import_failed",
            format!("{} job returned no assets", host.engine_name),
        ));
    }
    if let Some(imported) = records_source(&dir, &records)? {
        let mut project = Project::open(&dir, Access::Write).map_err(|e| paid(e.into()))?;
        let placed = place_generated(&mut project, &tools, host.tracks.video, &imported)
            .inspect_err(|_| spend_placement(&orch, &rid))
            .map_err(paid)?;
        orch.ack_imports(records)?;
        let _ = orch.flush_acks();
        return Ok(json!({
            "status": "generated_source",
            "request_id": rid,
            "job_id": sub.job_id,
            "deduplicated": sub.deduplicated,
            "manifest": placed,
            "revision": project.revision_summary(),
        }));
    }
    // Another writer holding the project is a usual failure here.
    let mut project = Project::open(&dir, Access::Write).map_err(|e| paid(e.into()))?;
    let mut imports = Vec::new();
    let mut placed = Vec::new();
    for rec in &records {
        // Images are not timeline sources themselves: placement derives a still clip.
        let info = if is_still(rec, spec.kind) {
            None
        } else {
            Some(
                register_in_place(&mut project, &tools, &rec.media_rel, Some(&rec.blake3))
                    .map_err(|e| paid(e.into()))?
                    .info,
            )
        };
        (host.sink)(
            json!({"event": "import.done", "request_id": rid, "job_id": rec.job_id,
            "asset_id": rec.asset_id, "path": rec.media_rel,
            "source_id": info.as_ref().map(|i| i.id.to_string()),
            "needs_probe": rec.needs_probe}),
        );
        imports.push(json!({"job_id": rec.job_id, "asset_id": rec.asset_id,
            "path": rec.media_rel, "blake3": rec.blake3, "kind": rec.kind,
            "provider": rec.provider, "model": rec.model,
            "est_usd": job.est_usd, "actual_usd": job.actual_usd,
            "needs_probe": rec.needs_probe, "source": info.as_ref().map(source_json)}));
    }
    if let Some((mode, _)) = planned {
        // Only the first asset is placed; a job normally has exactly one.
        let rec = &records[0];
        let d = host.defaults;
        let outcome = place::place(
            &mut project,
            &tools,
            host.tracks,
            &asset(rec, spec.kind),
            &PlaceArgs {
                mode,
                clip_id: format!("gen-{}", clip_key(rec)),
                still_s: input.duration_s.unwrap_or(d.still_s),
                start_s: input.start_s,
                end_s: input.end_s,
                link_clip: input.link_clip.clone(),
                duck_db: input.duck_db.unwrap_or(d.duck_db),
                gain_db: input.gain_db.unwrap_or(d.gain_db),
            },
            cancel,
        );
        placed = match outcome {
            Ok(placed) => placed,
            Err(e) => {
                spend_placement(&orch, &rid);
                return Err(paid(e.into()));
            }
        };
    }
    orch.ack_imports(records)?;
    let _ = orch.flush_acks();
    Ok(json!({
        "status": "generated", "request_id": rid, "job_id": sub.job_id,
        "deduplicated": sub.deduplicated, "imports": imports, "placed": placed,
        "revision": project.revision_summary(),
    }))
}
