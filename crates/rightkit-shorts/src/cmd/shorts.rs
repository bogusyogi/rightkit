//! `shorts.propose` and `shorts.accept`. Proposals are saved under `<project>/analysis/`; an
//! accepted one becomes a project variant, is rendered from that variant's own timeline and
//! passes the render QA gate. A finished render of the same revision and finishing is reused.
//!
//! The finished look comes from the host ([`ShortsHost`]): settings, captions, framing,
//! colour and audio are the product's rules.

use std::any::Any;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use rightkit_autoedit::cuts::{CutConfig, Preset as CutPreset};
use rightkit_autoedit::variants::{self, Provenance, Variant};
use rightkit_captions::{Cue, TimedWord};
use rightkit_engine_host::env::Env;
use rightkit_review::render_qa::{self, QaExpect, QaSpec, QaTools};
use rightkit_timeline::{AudioRole, FaceTracks, FitPolicy, Preset, SourceId, Timeline};
use rightkit_video_project::engine::{
    analysis_dir, bad, find_source, load_envelope, load_transcript, media_tools, project_font,
    read_json, shorts_path, write_json,
};
use rightkit_video_project::loudness::LoudnessSetting;
use rightkit_video_project::render::{
    self, EncoderChoice, RenderOptions, RenderOrigin, RenderTarget,
};
use rightkit_video_project::{reuse, source, Access, MediaTools, Project, ProjectError};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::keep::refuse_edited_variant;
use crate::{
    build_short, propose_shorts_ranked, AnthropicProvider, MomentProvider, Proposals, ProposeInput,
    ShortOptions, ShortPlan, ShortsProfile,
};

/// The finished look of one short, resolved by the host from its own settings.
pub struct ShortFinish {
    /// Captions to burn, on the output timeline; empty burns none.
    pub captions: Vec<Cue>,
    pub caption_words: Vec<TimedWord>,
    pub caption_style: Option<String>,
    /// Approved face tracks for this timeline and preset.
    pub face_tracks: Option<FaceTracks>,
    pub video_pre: BTreeMap<SourceId, Vec<String>>,
    pub video_post: Vec<String>,
    pub audio_post: Vec<String>,
    pub encoder: EncoderChoice,
    pub encoder_args: Vec<String>,
    /// Lay a room-tone bed in the cut gaps.
    pub room_tone: bool,
}

/// One cancellable render job of the host.
pub struct RenderJob {
    pub id: String,
    pub cancel: Arc<AtomicBool>,
    pub timeout: Duration,
    /// Keeps the job registered until the render and its QA are over.
    pub guard: Box<dyn Any>,
}

pub trait ShortsHost {
    /// A settings or framing error fails the render rather than dropping the finish.
    fn finish(
        &self,
        dir: &Path,
        project: &Project,
        tools: &MediaTools,
        timeline: &Timeline,
        preset: Preset,
    ) -> Result<ShortFinish, ProjectError>;

    /// Output-millisecond dialogue windows under which music is ducked.
    fn speech_windows(&self, dir: &Path, timeline: &Timeline) -> Vec<(u64, u64)>;

    fn render_job(&self) -> Result<RenderJob, ProjectError>;

    /// QA tools carrying the host's critic binary and staging names.
    fn qa_tools(&self, tools: &MediaTools) -> Result<QaTools, ProjectError>;
}

/// `count` is how many proposals to return when the request names none.
pub fn m_shorts_propose(
    dir: &Path,
    params: &Value,
    count: usize,
    dry_run: bool,
) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        source: String,
        count: Option<usize>,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let p = Project::open(dir, Access::Read)?;
    let record = find_source(&p, &q.source)?.clone();
    let t = load_transcript(&p, record.id.as_str())?;
    let input = ProposeInput::new(&t);
    let profile = ShortsProfile::default();
    // The LLM ranks when a key is in the OS secret store; with none, it ranks heuristically.
    let key_provider = AnthropicProvider::from_secret_store(None);
    let provider: Result<&dyn MomentProvider, String> = match key_provider.as_ref() {
        Ok(p) => Ok(p as &dyn MomentProvider),
        Err(e) => Err(e.to_string()),
    };
    let proposals = propose_shorts_ranked(&input, &profile, q.count.unwrap_or(count), provider)
        .map_err(|e| bad(e.to_string()))?;
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {"command": "shorts.propose", "source": record.id.as_str()},
            "proposals": proposals.proposals,
            "ranking": proposals.ranking,
            "rejected": proposals.rejected.len(),
            "windows_considered": proposals.windows_considered,
        }));
    }
    write_json(&shorts_path(dir, record.id.as_str()), &proposals)?;
    Ok(json!({
        "status": "proposed",
        "source": record.id.as_str(),
        "proposals": proposals.proposals,
        "ranking": proposals.ranking,
        "rejected": proposals.rejected.len(),
        "windows_considered": proposals.windows_considered,
    }))
}

/// `srt` is the short's own captions (empty when it has none), judged with the render.
fn qa_expect(timeline: &Timeline, srt: &str) -> QaExpect {
    QaExpect {
        duration_ms: Some(
            timeline
                .fps
                .frame_to_ticks(timeline.total_frames())
                .to_units(1000),
        ),
        fps: Some(timeline.fps),
        captions_srt: (!srt.is_empty()).then(|| srt.to_string()),
        ..QaExpect::default()
    }
}

pub fn m_shorts_accept(
    dir: &Path,
    params: &Value,
    env: &Env,
    host: &dyn ShortsHost,
    dry_run: bool,
    progress: &mut dyn FnMut(&Value),
) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        source: String,
        proposal: String,
        name: Option<String>,
        /// Optional trimmed bounds (source ms); snapped to word edges.
        start_ms: Option<u64>,
        end_ms: Option<u64>,
        /// Render the finished short (default true); false persists the variant only.
        render: Option<bool>,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let p = Project::open(dir, Access::Read)?;
    let record = find_source(&p, &q.source)?.clone();
    let t = load_transcript(&p, record.id.as_str())?;
    let proposals_path = shorts_path(dir, record.id.as_str());
    if !proposals_path.is_file() {
        return Err(bad("no saved proposals; run shorts.propose first"));
    }
    let proposals: Proposals = read_json(&proposals_path)?;
    let mut proposal = proposals
        .proposals
        .iter()
        .find(|pr| pr.id == q.proposal)
        .cloned()
        .ok_or_else(|| bad(format!("no proposal {:?}", q.proposal)))?;
    proposal
        .trim(&t, q.start_ms, q.end_ms)
        .map_err(|e| bad(e.to_string()))?;
    let info = p.timeline().source(&record.id).cloned().ok_or_else(|| {
        bad("source is registered in project meta but not on the timeline; add it first")
    })?;
    let envelope = load_envelope(&p, record.id.as_str());
    let plan = build_short(
        &proposal,
        &t,
        &info,
        p.meta.fps,
        &ShortOptions::default(),
        envelope.as_deref(),
    )
    .map_err(|e| bad(e.to_string()))?;
    let name = q.name.unwrap_or_else(|| plan.variant_id.clone());
    refuse_edited_variant(dir, &name).map_err(|e| bad(e.to_string()))?;
    let mut store = plan.variant_store().map_err(|e| bad(e.to_string()))?;
    rightkit_autoedit::cmd::mic::inherit_attachments(p.timeline(), &mut store)?;
    let plan_json = plan.cut_plan.to_json();
    // Persist as a project variant so review/undo/promote work uniformly.
    let variant = Variant {
        name: name.clone(),
        provenance: Provenance {
            schema_version: 1,
            kind: variants::VARIANT_KIND.into(),
            name: name.clone(),
            source_blake3: record.id.as_str().to_string(),
            transcript_blake3: variants::transcript_blake3(&t),
            preset: CutPreset::Tight,
            custom: false,
            config: CutConfig::tight(),
            plan_blake3: rightkit_fs::digest::blake3_bytes(&plan_json),
            timeline_blake3: store.head_hash(),
            fps: p.meta.fps,
            output_frames: plan.output_frames,
            clips: plan.cut_plan.kept.len(),
            cuts: plan.cut_plan.removed.len(),
            kept_words: plan.cut_plan.kept_words.len(),
        },
        plan: plan.cut_plan.clone(),
        store,
    };
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {
                "command": "shorts.accept",
                "variant": name,
                "output_frames": plan.output_frames,
                "render": q.render.unwrap_or(true),
                "out_name": plan.request.out_name,
            },
        }));
    }
    // save_variant returns the variant's timeline.json; its parent is the
    // variant directory (captions, record).
    let dir_path = variants::save_variant(dir, &variant, true)
        .map_err(|e| bad(e.to_string()))?
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| bad("variant has no directory"))?;
    if !plan.srt.is_empty() {
        let srt_path = dir_path.join("captions.srt");
        rightkit_fs::atomic_write_with(
            &srt_path,
            rightkit_fs::AtomicOptions {
                create_parents: true,
                ..Default::default()
            },
            |file| file.write_all(plan.srt.as_bytes()),
        )
        .map_err(|e| ProjectError::io(format!("writing {}", srt_path.display()), e.into()))?;
    }

    let rendered = if q.render.unwrap_or(true) {
        render_and_qa(dir, env, host, &p, &variant, &plan, progress)?
    } else {
        Value::Null
    };
    Ok(json!({
        "status": "accepted",
        "variant": name,
        "dir": dir_path.display().to_string(),
        "output_frames": plan.output_frames,
        "render_request": plan.request,
        "rendered": rendered,
    }))
}

/// Renders the variant's own revision timeline and QAs the file. The main store is never
/// promoted or touched, so a crash mid-render cannot strand the project on the variant.
fn render_and_qa(
    dir: &Path,
    env: &Env,
    host: &dyn ShortsHost,
    p: &Project,
    variant: &Variant,
    plan: &ShortPlan,
    progress: &mut dyn FnMut(&Value),
) -> Result<Value, ProjectError> {
    let req = &plan.request;
    let tools = media_tools(env)?;
    let target = RenderTarget {
        dir: &p.dir,
        timeline: variant.store.timeline(),
        head_hash: variant.store.head_hash(),
        cursor: variant.store.cursor(),
    };
    for placed in &target.timeline.sources {
        let record = p.source_record(&placed.id).ok_or_else(|| {
            ProjectError::SourceNotFound(format!("{} (not registered)", placed.id))
        })?;
        source::verify_record(p, record)?;
    }
    let job = host.render_job()?;
    let finish = host.finish(dir, p, &tools, target.timeline, req.preset)?;
    let fit = match (finish.face_tracks, &req.fit) {
        (Some(tracks), _) => Some(FitPolicy::FaceCenter(tracks)),
        (None, FitPolicy::FaceCenter(_)) => {
            return Err(bad(
                "variant requests tracked reframing but no approved plan covers it",
            ))
        }
        (None, f) => Some(f.clone()),
    };
    let has_music = target
        .timeline
        .audio_tracks
        .iter()
        .any(|t| t.role == AudioRole::Music);
    let opts = RenderOptions {
        preset: req.preset,
        encoder: finish.encoder,
        out_name: Some(req.out_name.clone()),
        job: job.id.clone(),
        timeout: job.timeout,
        cancel: job.cancel.clone(),
        font: project_font(env, dir)?,
        fit,
        loudness: if req.loudness_normalize {
            LoudnessSetting::default()
        } else {
            LoudnessSetting::Off
        },
        captions: finish.captions,
        caption_style: finish.caption_style,
        caption_words: finish.caption_words,
        video_pre: finish.video_pre,
        video_post: finish.video_post,
        audio_post: finish.audio_post,
        music_duck_windows: if has_music {
            host.speech_windows(dir, target.timeline)
        } else {
            Vec::new()
        },
        encoder_args: finish.encoder_args,
        origin: RenderOrigin::Variant {
            name: variant.name.clone(),
            project_head_hash: p.store.head_hash(),
        },
    };
    let spec = || QaSpec::preset(req.preset.name()).map_err(|e| bad(e.to_string()));
    let expect = qa_expect(target.timeline, &plan.srt);
    let failed_qa = |e: render_qa::QaError| bad(format!("short QA failed: {e}"));

    // A completed accept is content-addressed by its derived timeline and deterministic
    // output name, so an already-finished short is rendered exactly once.
    if let Some(existing) = reuse::existing_render(&target, &opts)? {
        let qa_tools = host.qa_tools(&tools)?;
        let spec = spec()?;
        let report = match render_qa::verify_receipt(dir, &existing.hash) {
            Ok(verified) if verified.receipt.preset == req.preset.name() => verified.report,
            _ => {
                render_qa::qa_gate(dir, &qa_tools, &existing.output, &spec, &expect)
                    .map_err(failed_qa)?
                    .report
            }
        };
        return Ok(json!({
            "output": existing.output.display().to_string(),
            "bytes": existing.bytes,
            "job": Value::Null,
            "deliverable": req.deliverable,
            "record": existing.record_path.display().to_string(),
            "qa": {
                "status": report.status,
                "receipt": render_qa::receipt::receipt_path(dir, &existing.hash)
                    .display()
                    .to_string(),
            },
            "cached": true,
        }));
    }

    let analysis = finish.room_tone.then(|| analysis_dir(dir));
    let prepared = render::prepare_with_target_room_tone(
        &target,
        &tools,
        &opts,
        &env.os,
        &|id| {
            let record = p
                .source_record(id)
                .ok_or_else(|| ProjectError::SourceNotFound(format!("{id} (not registered)")))?;
            source::verify_record(p, record)
        },
        analysis.as_deref(),
    )?;
    let total_ms = prepared.total_ms;
    let report = render::execute(&prepared, &tools, &opts, &mut |ev| {
        progress(&json!({
            "event": "render.progress",
            "job": job.id,
            "frame": ev.frame,
            "out_time_ms": ev.out_time_ms,
            "total_ms": total_ms,
        }));
    })
    .map_err(|e| bad(format!("short render failed: {e}")))?;
    // QA the delivered file through the same gate as `qa.run`.
    let qa_tools = host.qa_tools(&tools)?;
    let qa =
        render_qa::qa_gate(dir, &qa_tools, &report.output, &spec()?, &expect).map_err(failed_qa)?;
    Ok(json!({
        "output": report.output.display().to_string(),
        "bytes": report.bytes,
        "job": job.id,
        "deliverable": req.deliverable,
        "record": report.record_path.display().to_string(),
        "qa": {"status": qa.report.status, "receipt": qa.receipt_path.display().to_string()},
    }))
}
