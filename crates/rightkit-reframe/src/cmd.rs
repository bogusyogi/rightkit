//! The project's `reframe.*` commands and the framing step of a delivery render.
//!
//! Requires the `engine-commands` feature.

use std::collections::BTreeSet;
use std::path::Path;

use chrono::Utc;
use rightkit_engine_host::env::Env;
use rightkit_timeline::{FaceTracks, Preset, Timeline};
use rightkit_video_project::engine::{
    analysis_dir, bad, find_source, load_transcript, media_tools,
};
use rightkit_video_project::source::verify_record;
use rightkit_video_project::{Access, Project, ProjectError};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::plan::{PlanParams, ReframePlan};
use crate::store::{self, StoreError};

/// What the commands take from the host.
pub struct Host<'a> {
    /// Locates the bundled ffmpeg and ffprobe.
    pub env: &'a Env,
    /// Where the face detector model is kept.
    pub models_root: &'a Path,
    /// The host's id in the shared model store.
    pub app_id: &'a str,
}

impl From<StoreError> for ProjectError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::Refused(message) => bad(message),
            StoreError::Corrupt(message) => ProjectError::Corrupt(message),
            StoreError::Io { context, source } => ProjectError::io(context, source),
        }
    }
}

fn parse<T: serde::de::DeserializeOwned>(params: &Value) -> Result<T, ProjectError> {
    serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))
}

fn summary(plan: &ReframePlan, path: &Path) -> Value {
    json!({
        "plan_path": path.display().to_string(),
        "plan_hash": plan.plan_hash(),
        "mode": plan.mode,
        "target_aspect": plan.target_aspect,
        "output": [plan.output_width, plan.output_height],
        "crop": [plan.crop_width, plan.crop_height],
        "duration_ms": plan.duration_ms,
        "keyframes": plan.keyframes.len(),
        "anchors": plan.anchors.len(),
        "anchors_approved": plan.anchors.iter().filter(|a| a.approved).count(),
        "approved": plan.require_approved().is_ok(),
        "approval": plan.approval,
        "detector": plan.detector,
        "stats": plan.stats,
        "fallback": plan.fallback,
        "plan": plan,
    })
}

/// `reframe.analyze`, and `reframe.analyze_missing` with `only_missing`, which keeps a plan
/// that already exists.
pub fn m_reframe_analyze(
    host: &Host,
    dir: &Path,
    params: &Value,
    dry_run: bool,
    only_missing: bool,
    progress: &mut dyn FnMut(&Value),
) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        source: String,
        zoom: Option<f64>,
        width: Option<u32>,
        height: Option<u32>,
        aspect: Option<String>,
    }
    let q: P = parse(params)?;
    let tools = media_tools(host.env)?;
    let reframe_tools = crate::Tools::new(&tools.ffmpeg, &tools.ffprobe);
    let p = Project::open(dir, Access::Read)?;
    let record = find_source(&p, &q.source)?.clone();
    let media = verify_record(&p, &record)?;
    let invalid = || bad("invalid reframe aspect, zoom or dimensions");
    let aspect = q
        .aspect
        .as_deref()
        .map(store::parse_aspect)
        .transpose()
        .map_err(|_| invalid())?;
    if q.zoom.is_some_and(|z| !z.is_finite() || z <= 0.0)
        || q.width == Some(0)
        || q.height == Some(0)
        || q.width.is_some() != q.height.is_some()
    {
        return Err(invalid());
    }
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {
                "command": if only_missing { "reframe.analyze_missing" } else { "reframe.analyze" },
                "source": q.source
            },
        }));
    }
    let speech = load_transcript(&p, record.id.as_str())
        .ok()
        .map(|t| crate::speech_spans(&t));
    drop(p);

    progress(&json!({"event": "reframe.analyze.started", "source": record.id.as_str()}));
    let evidence = crate::analyze_with_yunet(
        &reframe_tools,
        &media,
        host.models_root,
        host.app_id,
        &crate::AnalyzeOptions {
            speech,
            ..Default::default()
        },
    )
    .map_err(|e| bad(format!("reframe analysis failed: {e}")))?;

    let mut plan_params = PlanParams::default();
    if let Some(zoom) = q.zoom {
        plan_params.zoom = zoom;
    }
    if let (Some(w), Some(h)) = (q.width, q.height) {
        plan_params.output_width = w;
        plan_params.output_height = h;
    }
    if let Some((w, h)) = aspect {
        plan_params.aspect_w = w;
        plan_params.aspect_h = h;
    }
    let plan =
        crate::plan_from_evidence(&evidence, &plan_params).map_err(|e| bad(e.to_string()))?;
    let path = store::plan_path(&analysis_dir(dir), record.id.as_str(), &plan.target_aspect)?;
    let _plan_lock = store::lock(&path)?;
    if only_missing {
        match std::fs::symlink_metadata(&path) {
            Ok(_) => return Ok(summary(&store::read(&path)?, &path)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(ProjectError::io(
                    format!("checking {}", path.display()),
                    error,
                ))
            }
        }
    }
    store::save(&path, &plan)?;
    progress(&json!({"event": "reframe.analyze.done", "source": record.id.as_str()}));
    let mut out = summary(&plan, &path);
    out["status"] = json!("planned");
    out["source"] = json!(record.id.as_str());
    if let Some(a) = q.aspect {
        out["requested_aspect"] = json!(a);
    }
    Ok(out)
}

/// `reframe.show`.
pub fn m_reframe_show(dir: &Path, params: &Value) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        source: String,
        /// Target aspect of the stored plan ("9:16" default; "1:1" for square).
        aspect: Option<String>,
    }
    let q: P = parse(params)?;
    let p = Project::open(dir, Access::Read)?;
    let record = find_source(&p, &q.source)?;
    let aspect = q.aspect.as_deref().unwrap_or("9:16");
    let plans = analysis_dir(dir);
    let plan = store::load(&plans, record.id.as_str(), aspect)?;
    Ok(summary(
        &plan,
        &store::plan_path(&plans, record.id.as_str(), aspect)?,
    ))
}

/// `reframe.approve`.
pub fn m_reframe_approve(dir: &Path, params: &Value, dry_run: bool) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        source: String,
        /// Approve a single anchor index; `all: true` approves every anchor then the plan;
        /// `approve: true` records plan approval once every anchor is approved.
        anchor: Option<usize>,
        all: Option<bool>,
        approve: Option<bool>,
        approver: Option<String>,
        /// Target aspect of the plan to approve ("9:16" default).
        aspect: Option<String>,
    }
    let q: P = parse(params)?;
    let p = Project::open(dir, Access::Read)?;
    let record = find_source(&p, &q.source)?;
    let aspect = q.aspect.as_deref().unwrap_or("9:16");
    let plans = analysis_dir(dir);
    let path = store::plan_path(&plans, record.id.as_str(), aspect)?;
    let _plan_lock = if dry_run {
        None
    } else {
        Some(store::lock(&path)?)
    };
    let mut plan = store::load(&plans, record.id.as_str(), aspect)?;
    if let Some(i) = q.anchor {
        plan.approve_anchor(i).map_err(|e| bad(e.to_string()))?;
    }
    let approver = q.approver.as_deref().unwrap_or("user");
    if q.all.unwrap_or(false) {
        plan.approve_all(approver, Utc::now())
            .map_err(|e| bad(e.to_string()))?;
    } else if q.approve.unwrap_or(false) {
        plan.approve(approver, Utc::now())
            .map_err(|e| bad(e.to_string()))?;
    }
    if dry_run {
        let mut out = summary(&plan, &path);
        out["dry_run"] = json!(true);
        return Ok(out);
    }
    store::save(&path, &plan)?;
    let mut out = summary(&plan, &path);
    out["status"] = json!("approved_updated");
    Ok(out)
}

/// `reframe.approve_checked`: approves exactly the plan the review screen showed.
pub fn m_reframe_approve_checked(
    dir: &Path,
    params: &Value,
    dry_run: bool,
) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        source: String,
        aspect: String,
        expected_plan_hash: String,
        all: bool,
        approver: String,
    }
    let q: P = parse(params)?;
    if q.expected_plan_hash.trim().is_empty() || !q.all || q.approver != "ui" {
        return Err(bad(
            "checked approval requires expected_plan_hash, all: true and approver: ui",
        ));
    }
    let p = Project::open(dir, Access::Read)?;
    let record = find_source(&p, &q.source)?;
    let plans = analysis_dir(dir);
    let path = store::plan_path(&plans, record.id.as_str(), &q.aspect)?;
    let _plan_lock = if dry_run {
        None
    } else {
        Some(store::lock(&path)?)
    };
    let mut plan = store::load(&plans, record.id.as_str(), &q.aspect)?;
    if plan.plan_hash() != q.expected_plan_hash {
        return Err(bad(
            "reframe plan changed since review; reload before approving",
        ));
    }
    plan.approve_all("ui", Utc::now())
        .map_err(|e| bad(e.to_string()))?;
    if !dry_run {
        store::save(&path, &plan)?;
    }
    let mut out = summary(&plan, &path);
    if dry_run {
        out["dry_run"] = json!(true);
    } else {
        out["status"] = json!("approved_updated");
    }
    Ok(out)
}

/// `reframe.render`. `auto` is the host's saved framing policy; a dry run ignores it and
/// writes nothing.
pub fn m_reframe_render(
    host: &Host,
    dir: &Path,
    params: &Value,
    auto: bool,
    dry_run: bool,
) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        source: String,
        out: Option<String>,
        /// Target aspect of the approved plan to render ("9:16" default).
        aspect: Option<String>,
    }
    let q: P = parse(params)?;
    let tools = media_tools(host.env)?;
    let reframe_tools = crate::Tools::new(&tools.ffmpeg, &tools.ffprobe);
    let p = Project::open(dir, Access::Read)?;
    let record = find_source(&p, &q.source)?.clone();
    let media = p.source_path(&record);
    let aspect = q.aspect.as_deref().unwrap_or("9:16");
    let plan = delivery_plan(
        host,
        dir,
        record.id.as_str(),
        aspect,
        auto && !dry_run,
        &mut |_| {},
    )?;
    // Plan and anchor approval are checked again here, and the source hash inside `render`.
    plan.require_approved().map_err(|e| bad(e.to_string()))?;
    drop(p);

    let name = q.out.unwrap_or_else(|| {
        format!(
            "reframe-{}-{}.mp4",
            record.id.as_str(),
            &plan.plan_hash()[..8]
        )
    });
    if !crate::store::is_plain_file_name(&name) {
        return Err(bad("out must be a file name, not a path"));
    }
    let out_path = dir.join("renders").join(&name);
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {
                "command": "reframe.render",
                "output": out_path.display().to_string(),
                "plan_hash": plan.plan_hash(),
            },
        }));
    }
    let encode = tools.intermediate(rightkit_ffmpeg::encoders::IntermediateFormat::Yuv420p8)?;
    let mut video_args: Vec<String> = encode.args.iter().map(|a| a.to_string()).collect();
    video_args.extend(["-pix_fmt".to_string(), "yuv420p".to_string()]);
    let options = crate::RenderOptions {
        video_args,
        ..crate::RenderOptions::default()
    };
    let receipt = crate::render(&reframe_tools, &media, &plan, &out_path, &options)
        .map_err(|e| bad(format!("reframe render failed: {e}")))?;
    Ok(json!({
        "status": if receipt.reused { "reused" } else { "rendered" },
        "output": out_path.display().to_string(),
        "receipt": receipt,
    }))
}

/// The plan a delivery uses. With `auto` (the host's saved policy) a missing plan is analysed
/// and a tracked one approved, leaving the same analysis and receipt as a review; without it
/// the stored plan is only read.
pub fn delivery_plan(
    host: &Host,
    dir: &Path,
    source: &str,
    aspect: &str,
    auto: bool,
    progress: &mut dyn FnMut(&Value),
) -> Result<ReframePlan, ProjectError> {
    let plans = analysis_dir(dir);
    let path = store::plan_path(&plans, source, aspect)?;
    if auto && store::load_if_present(&plans, source, aspect)?.is_none() {
        m_reframe_analyze(
            host,
            dir,
            &json!({"source": source, "aspect": aspect}),
            false,
            true,
            progress,
        )?;
    }
    let _plan_lock = if auto {
        Some(store::lock(&path)?)
    } else {
        None
    };
    let mut plan = store::load(&plans, source, aspect)?;
    if auto {
        let p = Project::open(dir, Access::Read)?;
        let record = find_source(&p, source)?;
        verify_record(&p, record)?;
        let video = p
            .timeline()
            .source(&record.id)
            .and_then(|s| s.video.as_ref())
            .ok_or_else(|| bad("framing requires a video source"))?;
        if plan.source_blake3 != record.id.as_str()
            || (plan.source_width, plan.source_height) != (video.width, video.height)
            || plan.target_aspect != aspect
        {
            return Err(bad(
                "reframe plan does not match source hash, dimensions or target aspect",
            ));
        }
        if store::auto_approve(&mut plan, Utc::now())? {
            store::save(&path, &plan)?;
            progress(
                &json!({"event": "reframe.approved", "source": source, "aspect": aspect, "approver": store::AUTO_APPROVER}),
            );
        }
    }
    Ok(plan)
}

/// The face tracks of a delivery render (see [`store::approved_face_tracks`]). With `auto`
/// the missing plans are made and approved first; a dry run passes `false` and keeps the
/// read-only gate.
pub fn delivery_face_tracks(
    host: &Host,
    dir: &Path,
    timeline: &Timeline,
    preset: Preset,
    auto: bool,
    progress: &mut dyn FnMut(&Value),
) -> Result<Option<FaceTracks>, ProjectError> {
    if let Some(aspect) = store::preset_aspect(preset).filter(|_| auto) {
        let mut prepared = BTreeSet::new();
        for clip in timeline.video_tracks.iter().flat_map(|t| &t.clips) {
            let Some(info) = timeline.source(&clip.source) else {
                continue;
            };
            let Some(video) = &info.video else { continue };
            if store::needs_framing(video.width, video.height, preset)
                && prepared.insert(info.id.as_str())
            {
                delivery_plan(host, dir, info.id.as_str(), aspect, true, progress)?;
            }
        }
    }
    Ok(store::approved_face_tracks(
        &analysis_dir(dir),
        timeline,
        preset,
    )?)
}
