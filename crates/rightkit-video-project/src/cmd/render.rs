//! `render`: the project timeline to a delivered file. Every placed source is reverified first,
//! the finished look comes from the host's finishing choices and framing ([`RenderHost`]), a
//! YouTube render that burns captions without a chosen style places them from the picture and saves
//! the evidence, music is ducked under speech, and a dry run writes nothing.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use rightkit_engine_host::env::Env;
use rightkit_timeline::{FaceTracks, Preset, Timeline};
use serde_json::{json, Value};

use crate::captions;
use crate::cmd::project::{open_mode, Request};
use crate::engine::{analysis_dir, bad, media_tools, project_font, write_json};
use crate::finishing::{saved_encoder, FinishRequest, Finishing};
use crate::loudness::LoudnessSetting;
use crate::render::{self, EncoderChoice, RenderOptions, RenderOrigin};
use crate::source::verify_placed;
use crate::{Project, ProjectError};

/// The parts of a render that live in the host.
pub trait RenderHost {
    /// Keeps the job registered; held until the file is written.
    type Job;

    /// Registers job `job`, cancelled by `cancel` when the caller already has a flag: its guard and
    /// the flag that cancels it.
    fn start_job(
        &self,
        job: &str,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Result<(Self::Job, Arc<AtomicBool>), ProjectError>;

    /// The application's finishing choices, which give the render its finished look.
    fn finishing(&self) -> &Finishing;

    /// The framing of `timeline` at `preset`; `auto` approves it without a reviewer.
    fn face_tracks(
        &self,
        project: &Project,
        timeline: &Timeline,
        preset: Preset,
        auto: bool,
        progress: &mut dyn FnMut(&Value),
    ) -> Result<Option<FaceTracks>, ProjectError>;
}

/// Runs a [`Request::Render`]. `default_timeout` bounds the encode of a request that names none;
/// progress goes out as `{"event":"progress","job":..,"frame":..,"out_time_ms":..,"total_ms":..}`.
pub fn m_render<H: RenderHost>(
    request: Request,
    env: &Env,
    default_timeout: Duration,
    host: &H,
    cancel_flag: Option<Arc<AtomicBool>>,
    dry_run: bool,
    progress: &mut dyn FnMut(&Value),
) -> Result<Value, ProjectError> {
    let Request::Render {
        dir,
        preset,
        encoder,
        out,
        job,
        timeout_secs,
    } = request
    else {
        return Err(bad("not a render request"));
    };
    let preset = render::parse_preset(&preset)?;
    // `auto` defers to the encoder saved in Settings; an explicit choice wins.
    let encoder = match EncoderChoice::parse(&encoder)? {
        EncoderChoice::Auto => saved_encoder(&dir, env)?,
        explicit => explicit,
    };
    let tools = media_tools(env)?;
    let job = job.unwrap_or_else(render::next_job_id);
    let p = Project::open(&dir, open_mode(dry_run))?;
    let (guard, cancel) = if dry_run {
        (None, Arc::new(AtomicBool::new(false)))
    } else {
        let (guard, cancel) = host.start_job(&job, cancel_flag)?;
        (Some(guard), cancel)
    };
    // Integrity errors must precede the finishing and framing gates (locked invariant).
    verify_placed(&p, p.timeline())?;
    let mut finish = host.finishing().main_render_finish(
        env,
        &p,
        &tools,
        FinishRequest {
            timeline: p.timeline(),
            preset,
            write: !dry_run,
        },
        &cancel,
        |auto| host.face_tracks(&p, p.timeline(), preset, auto, progress),
    )?;
    let caption_placement = std::mem::take(&mut finish.caption_placement);
    let room_tone = finish.room_tone;
    let mut opts = RenderOptions {
        preset,
        encoder,
        out_name: out,
        job: job.clone(),
        timeout: timeout_secs.map_or(default_timeout, Duration::from_secs),
        cancel,
        font: project_font(env, &p.dir)?,
        // Without a face track the preset's default applies (centre crop or letterbox).
        fit: None,
        loudness: LoudnessSetting::default(),
        captions: Vec::new(),
        caption_style: None,
        caption_words: Vec::new(),
        video_pre: Default::default(),
        video_post: Vec::new(),
        audio_post: Vec::new(),
        music_duck_windows: captions::music_duck_windows(&p.dir, p.timeline()),
        encoder_args: Vec::new(),
        origin: RenderOrigin::Main,
    };
    finish.apply(&mut opts);
    // The room-tone bed is written under the project, so a dry run has none.
    let analysis = (room_tone && !dry_run).then(|| analysis_dir(&p.dir));
    let prepared = render::prepare_with_room_tone(&p, &tools, &opts, &env.os, analysis.as_deref())?;
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {
                "command": "render",
                "job": job,
                "output": prepared.final_path.display().to_string(),
                "preset": preset.name(),
                "encoder": render::encoder_name(prepared.encoder),
                "total_frames": prepared.plan.total_frames,
                "duration_ms": prepared.total_ms,
                "sources_verified": prepared.verified_sources,
                "ffmpeg_args": prepared.command.args().len(),
            },
        }));
    }
    if !caption_placement.is_null() {
        write_json(
            &analysis_dir(&p.dir).join(format!("caption-placement-{}.json", p.store.head_hash())),
            &caption_placement,
        )?;
    }
    let total_ms = prepared.total_ms;
    let report = render::execute(&prepared, &tools, &opts, &mut |ev| {
        progress(&json!({
            "event": "progress",
            "job": job,
            "frame": ev.frame,
            "out_time_ms": ev.out_time_ms,
            "total_ms": total_ms,
        }));
    })?;
    drop(guard);
    Ok(json!({
        "status": "rendered",
        "caption_placement": caption_placement,
        "job": job,
        "output": report.output.display().to_string(),
        "bytes": report.bytes,
        "preset": preset.name(),
        "encoder": render::encoder_name(prepared.encoder),
        "frames": prepared.plan.total_frames,
        "duration_ms": prepared.total_ms,
        "head_hash": prepared.head_hash,
        "cursor": prepared.cursor,
        "elapsed_ms": report.run.elapsed_ms,
    }))
}
