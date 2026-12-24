//! `clip.export`: one source range through the same finish path as a project render. The source
//! is reverified, the range is snapped to the project's frames, and the file gets a render record
//! and the host's quality gate. Captions, framing, finishing and the gate are the host's
//! ([`ClipHost`]).

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use rightkit_engine_host::env::Env;
use rightkit_timeline::{Action, Preset, SourceInfo, Ticks, Timeline, TimelineStore, VideoClip};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::engine::{analysis_dir, bad, find_source, media_tools, project_font, settings_object};
use crate::loudness::LoudnessSetting;
use crate::render::{self, EncoderChoice, RenderOptions, RenderOrigin, RenderTarget};
use crate::source::verify_record;
use crate::{Access, MediaTools, Project, ProjectError};

/// What the host decides for every clip export.
pub struct ClipRules<'a> {
    /// Render preset used when the request names none.
    pub default_preset: &'a str,
    /// Longest the encode may run.
    pub timeout: Duration,
}

/// The parts of a clip export that live in the host.
pub trait ClipHost {
    /// Keeps the job registered; held until the quality gate has answered.
    type Job;

    /// Registers a render job: its guard, its id and the flag that cancels it.
    fn start_job(&self) -> Result<(Self::Job, String, Arc<AtomicBool>), ProjectError>;

    /// Carries what the project timeline holds for the clip's sources (microphone
    /// attachments) onto the clip's own timeline.
    fn attach(&self, project: &Timeline, clip: &mut TimelineStore) -> Result<(), ProjectError>;

    /// Sets the captions with their words and style, the framing and the finishing filters.
    fn dress(
        &self,
        project: &Project,
        tools: &MediaTools,
        clip: &Timeline,
        options: &mut RenderOptions,
    ) -> Result<(), ProjectError>;

    /// Runs the quality gate on the written file. The answer is returned as `qa`.
    fn gate(
        &self,
        tools: &MediaTools,
        clip: &Timeline,
        preset: Preset,
        output: &Path,
    ) -> Result<Value, ProjectError>;
}

pub fn m_clip_export<H: ClipHost>(
    dir: &Path,
    params: &Value,
    env: &Env,
    rules: &ClipRules,
    host: &H,
    dry_run: bool,
) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        source: String,
        start_ms: u64,
        end_ms: u64,
        preset: Option<String>,
        name: Option<String>,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    if q.end_ms <= q.start_ms {
        return Err(bad("end_ms must be after start_ms"));
    }
    let preset = render::parse_preset(q.preset.as_deref().unwrap_or(rules.default_preset))?;
    let p = Project::open(dir, Access::Read)?;
    let record = find_source(&p, &q.source)?.clone();
    let tools = media_tools(env)?;
    // BLAKE3-reverify before decode, the same invariant as `render`.
    verify_record(&p, &record)?;
    let media = p.source_path(&record);
    let probe = crate::ingest::probe_deep(&tools, &media)?;
    let info = SourceInfo {
        id: record.id.clone(),
        duration: probe.duration,
        video: crate::probe::probe_file(&tools, &media)?.video,
        has_audio: probe.has_audio,
    };
    let dur_ms = probe.duration.to_units(1000);
    if q.start_ms as i64 >= dur_ms {
        return Err(bad(format!(
            "start_ms {} is past the end of {}",
            q.start_ms, record.name
        )));
    }
    let end_ms = q.end_ms.min(dur_ms as u64);
    // Frame-align on the project fps so the clip lands on the render grid.
    let in_t = p.meta.fps.snap(Ticks::from_millis(q.start_ms as i64));
    let out_t = p.meta.fps.snap(Ticks::from_millis(end_ms as i64));
    if out_t <= in_t {
        return Err(bad("range is shorter than one frame on the project fps"));
    }

    // A new timeline already carries V1.
    let mut store = TimelineStore::new(p.meta.fps);
    store
        .apply(Action::RegisterSource { source: info })
        .map_err(|e| bad(e.to_string()))?;
    store
        .apply(Action::InsertClip {
            track_id: "V1".into(),
            index: 0,
            clip: VideoClip {
                id: "clip-1".into(),
                source: record.id.clone(),
                source_in: in_t,
                source_out: out_t,
            },
        })
        .map_err(|e| bad(e.to_string()))?;
    host.attach(p.timeline(), &mut store)?;

    let out_name = q
        .name
        .clone()
        .unwrap_or_else(|| format!("{}-clip-{}-{}", preset.name(), q.start_ms, end_ms));
    render::sanitize_out_name(&out_name)?;
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {
                "command": "clip.export",
                "source": record.id.as_str(),
                "range_ms": [in_t.to_units(1000), out_t.to_units(1000)],
                "preset": preset.name(),
                "out_name": format!("{out_name}.mp4"),
            },
        }));
    }

    let target = RenderTarget {
        dir: &p.dir,
        timeline: store.timeline(),
        head_hash: store.head_hash(),
        cursor: store.cursor(),
    };
    // Before the host's `dress`, which can write colour files under `renders/.color`.
    render::refuse_linked_outputs(dir, &[])?;
    let (_guard, job, cancel) = host.start_job()?;
    let mut options = RenderOptions {
        preset,
        encoder: EncoderChoice::Auto,
        out_name: Some(out_name.clone()),
        job: job.clone(),
        timeout: rules.timeout,
        cancel,
        font: project_font(env, dir)?,
        fit: None,
        loudness: LoudnessSetting::default(),
        captions: Vec::new(),
        caption_style: None,
        caption_words: Vec::new(),
        video_pre: Default::default(),
        video_post: Vec::new(),
        audio_post: Vec::new(),
        music_duck_windows: Vec::new(),
        encoder_args: Vec::new(),
        origin: RenderOrigin::Variant {
            name: format!("clip:{}:{}-{}", record.name, q.start_ms, end_ms),
            project_head_hash: p.store.head_hash(),
        },
    };
    host.dress(&p, &tools, target.timeline, &mut options)?;
    // Room tone: the project's `room_tone` setting, as the main render reads it.
    let room_tone = settings_object(&dir.join("settings.json"))?
        .get("room_tone")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let analysis = room_tone.then(|| analysis_dir(dir));
    let prepared = render::prepare_with_target_room_tone(
        &target,
        &tools,
        &options,
        &env.os,
        &|id| {
            let record = p
                .source_record(id)
                .ok_or_else(|| ProjectError::SourceNotFound(format!("{id} (not registered)")))?;
            verify_record(&p, record)
        },
        analysis.as_deref(),
    )?;
    let report = render::execute(&prepared, &tools, &options, &mut |_| {})
        .map_err(|e| bad(format!("clip export failed: {e}")))?;
    let qa = host.gate(&tools, target.timeline, preset, &report.output)?;
    Ok(json!({
        "status": "exported",
        "job": job,
        "output": report.output.display().to_string(),
        "name": format!("{out_name}.mp4"),
        "bytes": report.bytes,
        "record": report.record_path.display().to_string(),
        "qa": qa,
    }))
}
