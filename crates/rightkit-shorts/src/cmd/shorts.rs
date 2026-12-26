//! `shorts.propose` and `shorts.accept`. Proposals are saved under `<project>/analysis/`; an
//! accepted one becomes a project variant, is rendered from that variant's own timeline and
//! passes the render QA gate. A finished render of the same revision and finishing is reused.
//! [`render_variant`] is the render alone, for any saved variant.
//!
//! The finished look comes from the host ([`ShortsHost`]): settings, captions, framing,
//! colour and audio are the product's rules.

use std::any::Any;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use rightkit_autoedit::cuts::{CutConfig, Preset as CutPreset};
use rightkit_autoedit::variants::{self, Provenance, Variant};
use rightkit_engine_host::env::Env;
use rightkit_review::render_qa::{self, QaExpect, QaSpec, QaTools};
use rightkit_timeline::{FitPolicy, Preset, Timeline};
use rightkit_video_project::engine::{
    analysis_dir, bad, find_source, load_envelope, load_transcript, media_tools, project_font,
    read_json, shorts_path, write_json,
};
use rightkit_video_project::loudness::LoudnessSetting;
use rightkit_video_project::render::{self, RenderOptions, RenderOrigin, RenderTarget};
use rightkit_video_project::{captions, reuse, source, Access, MediaTools, Project, ProjectError};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::keep::refuse_edited_variant;
use crate::{
    build_short, propose_shorts_ranked, AnthropicProvider, MomentProvider, Proposals, ProposeInput,
    ProviderError, ShortOptions, ShortPlan, ShortsError, ShortsProfile,
};

/// The finished look of one short, resolved by the host from its own settings.
pub use rightkit_video_project::render::RenderFinish as ShortFinish;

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

    fn render_job(&self) -> Result<RenderJob, ProjectError>;

    /// QA tools carrying the host's critic binary and staging names.
    fn qa_tools(&self, tools: &MediaTools) -> Result<QaTools, ProjectError>;
}

/// Ranks with the model when `key_provider` yields one, else heuristically. A dry run neither
/// reads the key nor calls the model, which is a paid call.
fn rank<P: MomentProvider>(
    input: &ProposeInput<'_>,
    profile: &ShortsProfile,
    count: usize,
    dry_run: bool,
    key_provider: impl FnOnce() -> Result<P, ProviderError>,
) -> Result<Proposals, ShortsError> {
    if dry_run {
        let reason = "dry run: the model is not called".to_string();
        return propose_shorts_ranked(input, profile, count, Err(reason));
    }
    match key_provider() {
        Ok(p) => propose_shorts_ranked(input, profile, count, Ok(&p as &dyn MomentProvider)),
        Err(e) => propose_shorts_ranked(input, profile, count, Err(e.to_string())),
    }
}

/// `count` is how many proposals to return when the request names none. `key_service` is the
/// host's OS secret store service holding the model key.
pub fn m_shorts_propose(
    dir: &Path,
    params: &Value,
    count: usize,
    key_service: &str,
    dry_run: bool,
) -> Result<Value, ProjectError> {
    m_shorts_propose_with(dir, params, count, dry_run, || {
        AnthropicProvider::from_secret_store(key_service, None)
    })
}

/// `shorts.propose` with the model key behind `key_provider`, so a test can watch it being read.
fn m_shorts_propose_with<M: MomentProvider>(
    dir: &Path,
    params: &Value,
    count: usize,
    dry_run: bool,
    key_provider: impl FnOnce() -> Result<M, ProviderError>,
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
    let count = q.count.unwrap_or(count);
    let proposals =
        rank(&input, &profile, count, dry_run, key_provider).map_err(|e| bad(e.to_string()))?;
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {"command": "shorts.propose", "source": record.id.as_str()},
            "proposals": proposals.proposals,
            "ranking": proposals.ranking,
            "rejected": proposals.rejected.len(),
            "windows_considered": proposals.windows_considered,
            "windows_truncated": proposals.windows_truncated,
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
        "windows_truncated": proposals.windows_truncated,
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

/// What one render of a saved variant is told, beside the host's finished look.
pub struct VariantRender<'a> {
    pub variant: &'a Variant,
    pub preset: Preset,
    /// File stem under `renders/`.
    pub out_name: &'a str,
    /// Fit when no face track covers the timeline; `None` is the preset's own. A tracked fit is
    /// refused without approved tracks.
    pub fit: Option<&'a FitPolicy>,
    pub loudness: LoudnessSetting,
    /// Return the finished file of an identical render instead of rendering again.
    pub reuse: bool,
    /// Names an encode failure and reports it as `bad_input`; `None` returns it as it is.
    pub failure: Option<&'a str>,
}

/// The file of a variant render.
pub struct VariantFile {
    pub output: PathBuf,
    pub bytes: u64,
    pub record_path: PathBuf,
    /// The BLAKE3 of an identical finished render that was reused; `None` when this call rendered.
    pub reused: Option<String>,
    /// Still registered: hold it while the file is judged.
    pub job: RenderJob,
}

/// Renders a saved variant's own revision timeline. The main store is never promoted or touched,
/// so a crash mid-render cannot strand the project on the variant. Every source is reverified
/// before `job` registers the render and `finish` resolves its look.
pub fn render_variant(
    env: &Env,
    p: &Project,
    tools: &MediaTools,
    request: &VariantRender<'_>,
    job: impl FnOnce() -> Result<RenderJob, ProjectError>,
    finish: impl FnOnce(&Timeline, &mut dyn FnMut(&Value)) -> Result<ShortFinish, ProjectError>,
    progress: &mut dyn FnMut(&Value),
) -> Result<VariantFile, ProjectError> {
    let variant = request.variant;
    let target = RenderTarget {
        dir: &p.dir,
        timeline: variant.store.timeline(),
        head_hash: variant.store.head_hash(),
        cursor: variant.store.cursor(),
    };
    source::verify_timeline(p, target.timeline)?;
    let job = job()?;
    let finish = finish(target.timeline, &mut *progress)?;
    if finish.face_tracks.is_none() && matches!(request.fit, Some(FitPolicy::FaceCenter(_))) {
        return Err(bad(
            "variant requests tracked reframing but no approved plan covers it",
        ));
    }
    let room_tone = finish.room_tone;
    let mut opts = RenderOptions {
        preset: request.preset,
        encoder: finish.encoder,
        out_name: Some(request.out_name.to_string()),
        job: job.id.clone(),
        timeout: job.timeout,
        cancel: job.cancel.clone(),
        font: project_font(env, &p.dir)?,
        fit: request.fit.cloned(),
        loudness: request.loudness,
        captions: Vec::new(),
        caption_style: None,
        caption_words: Vec::new(),
        video_pre: Default::default(),
        video_post: Vec::new(),
        audio_post: Vec::new(),
        music_duck_windows: captions::music_duck_windows(&p.dir, target.timeline),
        encoder_args: Vec::new(),
        origin: RenderOrigin::Variant {
            name: variant.name.clone(),
            project_head_hash: p.store.head_hash(),
        },
    };
    finish.apply(&mut opts);

    if request.reuse {
        if let Some(existing) = reuse::existing_render(&target, &opts)? {
            return Ok(VariantFile {
                output: existing.output,
                bytes: existing.bytes,
                record_path: existing.record_path,
                reused: Some(existing.hash),
                job,
            });
        }
    }

    let analysis = room_tone.then(|| analysis_dir(&p.dir));
    let prepared = render::prepare_with_target_room_tone(
        &target,
        tools,
        &opts,
        &env.os,
        &|id| source::verify_id(p, id),
        analysis.as_deref(),
    )?;
    let total_ms = prepared.total_ms;
    let report = render::execute(&prepared, tools, &opts, &mut |ev| {
        progress(&json!({
            "event": "render.progress",
            "job": job.id,
            "frame": ev.frame,
            "out_time_ms": ev.out_time_ms,
            "total_ms": total_ms,
        }));
    })
    .map_err(|e| match request.failure {
        Some(failure) => bad(format!("{failure}: {e}")),
        None => e,
    })?;
    Ok(VariantFile {
        output: report.output,
        bytes: report.bytes,
        record_path: report.record_path,
        reused: None,
        job,
    })
}

/// Renders the accepted variant and QAs the file. A completed accept is content-addressed by its
/// derived timeline and deterministic output name, so a finished short is rendered exactly once.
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
    let file = render_variant(
        env,
        p,
        &tools,
        &VariantRender {
            variant,
            preset: req.preset,
            out_name: &req.out_name,
            fit: Some(&req.fit),
            loudness: if req.loudness_normalize {
                LoudnessSetting::default()
            } else {
                LoudnessSetting::Off
            },
            reuse: true,
            failure: Some("short render failed"),
        },
        || host.render_job(),
        |timeline, _| host.finish(dir, p, &tools, timeline, req.preset),
        progress,
    )?;
    // QA the delivered file through the same gate as `qa.run`.
    let qa_tools = host.qa_tools(&tools)?;
    let spec = || QaSpec::preset(req.preset.name()).map_err(|e| bad(e.to_string()));
    let expect = qa_expect(variant.store.timeline(), &plan.srt);
    let failed_qa = |e: render_qa::QaError| bad(format!("short QA failed: {e}"));

    if let Some(hash) = &file.reused {
        let spec = spec()?;
        let report = match render_qa::verify_receipt(dir, hash) {
            Ok(verified) if verified.receipt.preset == req.preset.name() => verified.report,
            _ => {
                render_qa::qa_gate(dir, &qa_tools, &file.output, &spec, &expect)
                    .map_err(failed_qa)?
                    .report
            }
        };
        return Ok(json!({
            "output": file.output.display().to_string(),
            "bytes": file.bytes,
            "job": Value::Null,
            "deliverable": req.deliverable,
            "record": file.record_path.display().to_string(),
            "qa": {
                "status": report.status,
                "receipt": render_qa::receipt::receipt_path(dir, hash)
                    .display()
                    .to_string(),
            },
            "cached": true,
        }));
    }

    let qa =
        render_qa::qa_gate(dir, &qa_tools, &file.output, &spec()?, &expect).map_err(failed_qa)?;
    Ok(json!({
        "output": file.output.display().to_string(),
        "bytes": file.bytes,
        "job": file.job.id,
        "deliverable": req.deliverable,
        "record": file.record_path.display().to_string(),
        "qa": {"status": qa.report.status, "receipt": qa.receipt_path.display().to_string()},
    }))
}

#[cfg(test)]
mod tests {
    use rightkit_timeline::{Fps, SourceId};
    use rightkit_transcript::{
        EndSource, ModelRef, Span, Transcript, Word, LEGACY_SCHEMA as SCHEMA,
    };
    use rightkit_video_project::engine::transcript_path;
    use rightkit_video_project::{SourceMode, SourceRecord};

    use super::*;

    fn transcript() -> Transcript {
        Transcript {
            schema: SCHEMA.into(),
            source_blake3: "ab".repeat(32),
            language: "en".into(),
            duration_ms: 3_000,
            words: vec![Word {
                text: "Hello.".into(),
                start_ms: 500,
                end_ms: 1_500,
                confidence: Some(0.9),
                end_source: EndSource::Model,
            }],
            vad: vec![Span {
                start_ms: 500,
                end_ms: 1_500,
            }],
            model: ModelRef {
                id: "synthetic".into(),
                revision: "1".into(),
                backend: "synthetic".into(),
            },
        }
    }

    #[test]
    fn a_dry_run_never_reads_the_key_or_calls_the_model() {
        let transcript = transcript();
        let proposals = rank::<AnthropicProvider>(
            &ProposeInput::new(&transcript),
            &ShortsProfile::default(),
            3,
            true,
            || panic!("a dry run read the model key"),
        )
        .unwrap();
        assert_eq!(proposals.ranking.method, "heuristic");
    }

    #[test]
    fn a_dry_run_propose_command_never_reads_the_key_or_writes_proposals() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("project");
        Project::init(&dir, None, Fps::new(30, 1).unwrap()).unwrap();
        let transcript = transcript();
        let id = transcript.source_blake3.clone();
        let mut project = Project::open(&dir, Access::Write).unwrap();
        project.meta.sources.push(SourceRecord {
            id: SourceId::new(id.clone()).unwrap(),
            name: "talk.mov".into(),
            mode: SourceMode::Copy,
            path: "media/talk.mov".into(),
            size: 1,
            added: "2026-01-01T00:00:00Z".into(),
        });
        project.save_meta().unwrap();
        drop(project);
        write_json(&transcript_path(&dir, &id), &transcript).unwrap();

        let reply = m_shorts_propose_with::<AnthropicProvider>(
            &dir,
            &json!({"source": "talk.mov"}),
            3,
            true,
            || panic!("a dry run read the model key"),
        )
        .unwrap();
        assert_eq!(reply["dry_run"], true);
        assert_eq!(reply["ranking"]["method"], "heuristic");
        assert!(!shorts_path(&dir, &id).exists());

        // The command the host calls passes `dry_run` on to the same path.
        let reply = m_shorts_propose(
            &dir,
            &json!({"source": "talk.mov"}),
            3,
            "rightkit-shorts-test-without-a-key",
            true,
        )
        .unwrap();
        assert_eq!(reply["dry_run"], true);
        assert_eq!(
            reply["ranking"]["fallback_reason"],
            "dry run: the model is not called"
        );
        assert!(!shorts_path(&dir, &id).exists());
    }
}
