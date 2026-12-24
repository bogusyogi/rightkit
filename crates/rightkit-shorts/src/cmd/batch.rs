//! The renders and QA of one output of a durable batch (`rightkit_video_project::batch`), for a
//! host's `BatchHost`. The main timeline goes through the host's own `render` and `qa.run`
//! methods. A saved variant is rendered from its own timeline and judged against it.

use std::any::Any;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use rightkit_autoedit::variants::{self, Variant};
use rightkit_engine_host::env::Env;
use rightkit_review::render_qa::batch::{batch_qa, gate_timeline};
use rightkit_review::render_qa::{QaReport, QaTools};
use rightkit_timeline::{Preset, Timeline};
use rightkit_video_project::batch::{BatchError, BatchQa, BatchRender};
use rightkit_video_project::engine::media_tools;
use rightkit_video_project::loudness::LoudnessSetting;
use rightkit_video_project::render::parse_preset;
use rightkit_video_project::{Access, MediaTools, Project, ProjectError};
use serde_json::{json, Value};

use super::shorts::{render_variant, RenderJob, ShortFinish, VariantRender};

fn internal(message: impl Into<String>) -> BatchError {
    BatchError::new("internal", message)
}

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn load(dir: &Path, name: &str) -> Result<Variant, BatchError> {
    variants::load_variant(dir, name).map_err(|e| BatchError::bad(format!("variant {name:?}: {e}")))
}

/// Renders the main timeline: `render` runs the host's `render` method with these params under
/// the run's cancellation flag and returns its reply.
pub fn render_main(
    request: BatchRender<'_>,
    progress: &mut dyn FnMut(&Value),
    render: impl FnOnce(&Value, Arc<AtomicBool>, &mut dyn FnMut(&Value)) -> Result<Value, BatchError>,
) -> Result<PathBuf, BatchError> {
    let mut params = json!({
        "dir": path_str(request.dir),
        "preset": request.preset,
        "encoder": "auto",
        "out": request.out_name,
        "job": request.stage_job,
    });
    if let Some(secs) = request.timeout_secs {
        params["timeout_secs"] = json!(secs);
    }
    let rendered = render(&params, request.cancel, progress)?;
    rendered["output"]
        .as_str()
        .map(PathBuf::from)
        .ok_or_else(|| internal("render reply has no output path"))
}

/// Renders saved variant `name`'s own timeline with the finished look every render uses: the
/// preset's own fit, default loudness, never a reused file. The main timeline is never touched.
///
/// `start_job` registers the render under the job id and cancellation flag it is given and
/// returns what holds it registered. `finish` resolves the look.
pub fn render_saved_variant(
    env: &Env,
    name: &str,
    request: BatchRender<'_>,
    default_timeout: Duration,
    start_job: impl FnOnce(
        &str,
        Arc<AtomicBool>,
    ) -> Result<(Box<dyn Any>, Arc<AtomicBool>), ProjectError>,
    finish: impl FnOnce(
        &Project,
        &MediaTools,
        &Timeline,
        Preset,
        &mut dyn FnMut(&Value),
    ) -> Result<ShortFinish, ProjectError>,
    progress: &mut dyn FnMut(&Value),
) -> Result<PathBuf, BatchError> {
    let preset = parse_preset(request.preset)?;
    let p = Project::open(request.dir, Access::Read)?;
    let variant = load(request.dir, name)?;
    let tools = media_tools(env)?;
    let file = render_variant(
        env,
        &p,
        &tools,
        &saved_variant_look(&variant, preset, request.out_name),
        || stage_render_job(&request, default_timeout, start_job),
        |timeline, progress| finish(&p, &tools, timeline, preset, progress),
        progress,
    )?;
    Ok(file.output)
}

/// A batch renders a saved variant with the preset's own fit and default loudness, and never
/// hands back an earlier file.
fn saved_variant_look<'a>(
    variant: &'a Variant,
    preset: Preset,
    out_name: &'a str,
) -> VariantRender<'a> {
    VariantRender {
        variant,
        preset,
        out_name,
        fit: None,
        loudness: LoudnessSetting::default(),
        reuse: false,
        failure: None,
    }
}

/// Registers the render under the stage job id and the run's cancellation flag, with the request's
/// own timeout when it names one.
fn stage_render_job(
    request: &BatchRender<'_>,
    default_timeout: Duration,
    start_job: impl FnOnce(
        &str,
        Arc<AtomicBool>,
    ) -> Result<(Box<dyn Any>, Arc<AtomicBool>), ProjectError>,
) -> Result<RenderJob, ProjectError> {
    let (guard, cancel) = start_job(request.stage_job, Arc::clone(&request.cancel))?;
    Ok(RenderJob {
        id: request.stage_job.to_string(),
        cancel,
        timeout: request
            .timeout_secs
            .map_or(default_timeout, Duration::from_secs),
        guard,
    })
}

/// QA of one output. The main timeline's render goes through `qa_run`, the host's `qa.run`
/// method, which expects the main timeline's length. A variant is judged against its own, with
/// the tools `qa_tools` builds.
pub fn qa_output(
    dir: &Path,
    variant: Option<&str>,
    output: &Path,
    preset: &str,
    qa_tools: impl FnOnce() -> Result<QaTools, BatchError>,
    qa_run: impl FnOnce(&Value) -> Result<Value, BatchError>,
) -> Result<BatchQa, BatchError> {
    let report: QaReport = match variant {
        None => {
            let mut reply = qa_run(&json!({
                "dir": path_str(dir),
                "render": path_str(output),
                "preset": preset,
            }))?;
            serde_json::from_value(reply["report"].take())
                .map_err(|e| internal(format!("qa.run report did not parse: {e}")))?
        }
        Some(name) => {
            let variant = load(dir, name)?;
            let tools = qa_tools()?;
            gate_timeline(dir, &tools, output, preset, variant.store.timeline())?
        }
    };
    Ok(batch_qa(dir, &report))
}

#[cfg(test)]
mod tests {
    use rightkit_autoedit::cuts::CutConfig;
    use rightkit_timeline::{Fps, SourceId, SourceInfo, Ticks, VideoStreamInfo};
    use rightkit_transcript::{
        EndSource, ModelRef, Span, Transcript, Word, LEGACY_SCHEMA as SCHEMA,
    };

    use super::*;

    fn variant() -> Variant {
        let hash = "ab".repeat(32);
        let source = SourceInfo {
            id: SourceId::new(hash.clone()).unwrap(),
            duration: Ticks::from_millis(3_000),
            video: Some(VideoStreamInfo {
                width: 1920,
                height: 1080,
                duration: None,
            }),
            has_audio: true,
        };
        let transcript = Transcript {
            schema: SCHEMA.into(),
            source_blake3: hash,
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
        };
        let fps = Fps::new(30, 1).unwrap();
        variants::create_variant("tight", &source, &transcript, None, CutConfig::tight(), fps)
            .unwrap()
    }

    #[test]
    fn a_saved_variant_is_rendered_fresh_with_the_presets_own_look() {
        let variant = variant();
        let look = saved_variant_look(&variant, Preset::Reels, "batch-b-tight");
        assert_eq!(look.preset, Preset::Reels);
        assert_eq!(look.out_name, "batch-b-tight");
        assert!(look.fit.is_none() && look.failure.is_none() && !look.reuse);
        assert_eq!(look.loudness, LoudnessSetting::default());
    }

    #[test]
    fn a_variant_render_is_registered_under_the_stage_job() {
        let default = Duration::from_secs(900);
        for (asked, expected) in [(None, default), (Some(60), Duration::from_secs(60))] {
            let request = request(Path::new("project"), asked);
            let registered = Arc::new(AtomicBool::new(false));
            let job = stage_render_job(&request, default, |id, cancel| {
                assert_eq!(id, "batch-b-stage");
                assert!(Arc::ptr_eq(&cancel, &request.cancel));
                Ok((Box::new(()) as Box<dyn Any>, Arc::clone(&registered)))
            })
            .unwrap();
            assert_eq!(job.id, "batch-b-stage");
            assert!(Arc::ptr_eq(&job.cancel, &registered));
            assert_eq!(job.timeout, expected);
        }
    }

    #[test]
    fn a_variant_render_that_cannot_start_registers_no_job() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("project");
        Project::init(&dir, None, Fps::new(30, 1).unwrap()).unwrap();
        variants::save_variant(&dir, &variant(), false).unwrap();
        let suite = rightkit_roots::Suite::per_run_temp("shorts-batch").unwrap();
        // No executable, so no bundled media tools either.
        let env = Env::new("windows", None, suite.app_root("app").unwrap(), None);
        let refused = |name: &str, preset: &str| {
            let mut request = request(&dir, None);
            request.preset = preset;
            render_saved_variant(
                &env,
                name,
                request,
                Duration::from_secs(1),
                |_, _| panic!("a refused render is not registered"),
                |_, _, _, _, _| panic!("a refused render gets no look"),
                &mut |_| {},
            )
            .unwrap_err()
        };
        assert_eq!(refused("tight", "cinema").code, "bad_input");
        assert_eq!(refused("missing", "youtube").code, "bad_input");
        assert_eq!(
            refused("tight", "youtube").code,
            ProjectError::MediaToolMissing(String::new()).code()
        );
    }

    fn request<'a>(dir: &'a Path, timeout_secs: Option<u64>) -> BatchRender<'a> {
        BatchRender {
            dir,
            variant: None,
            preset: "youtube",
            out_name: "batch-b-main",
            stage_job: "batch-b-stage",
            timeout_secs,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    #[test]
    fn the_main_timeline_is_rendered_by_the_render_method() {
        let dir = Path::new("project");
        for timeout in [None, Some(60)] {
            let mut sent = Value::Null;
            let output = render_main(request(dir, timeout), &mut |_| {}, |params, _, _| {
                sent = params.clone();
                Ok(json!({"output": "renders/out.mp4"}))
            })
            .unwrap();
            assert_eq!(output, Path::new("renders/out.mp4"));
            let mut expected = json!({"dir": "project", "preset": "youtube", "encoder": "auto",
                "out": "batch-b-main", "job": "batch-b-stage"});
            if let Some(secs) = timeout {
                expected["timeout_secs"] = json!(secs);
            }
            assert_eq!(sent, expected);
        }
        let error =
            render_main(request(dir, None), &mut |_| {}, |_, _, _| Ok(json!({}))).unwrap_err();
        assert_eq!(error.code, "internal");
    }

    #[test]
    fn only_the_main_render_is_judged_by_qa_run() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("project");
        Project::init(&dir, None, Fps::new(30, 1).unwrap()).unwrap();
        let mut sent = Value::Null;
        let error = qa_output(
            &dir,
            None,
            Path::new("out.mp4"),
            "youtube",
            || panic!("the main render needs no tools of its own"),
            |params| {
                sent = params.clone();
                Ok(json!({}))
            },
        )
        .err()
        .unwrap();
        assert_eq!(error.code, "internal");
        assert_eq!(sent["render"], json!("out.mp4"));
        assert_eq!(sent["preset"], json!("youtube"));
        let error = qa_output(
            &dir,
            Some("missing"),
            Path::new("out.mp4"),
            "youtube",
            || panic!("an unknown variant is refused first"),
            |_| panic!("a variant never goes through qa.run"),
        )
        .err()
        .unwrap();
        assert_eq!(error.code, "bad_input");
        assert!(
            error.message.starts_with("variant \"missing\": "),
            "{error}"
        );
    }
}
