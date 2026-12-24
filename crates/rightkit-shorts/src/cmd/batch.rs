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
        &VariantRender {
            variant: &variant,
            preset,
            out_name: request.out_name,
            fit: None,
            loudness: LoudnessSetting::default(),
            reuse: false,
            failure: None,
        },
        || {
            let (guard, cancel) = start_job(request.stage_job, Arc::clone(&request.cancel))?;
            Ok(RenderJob {
                id: request.stage_job.to_string(),
                cancel,
                timeout: request
                    .timeout_secs
                    .map_or(default_timeout, Duration::from_secs),
                guard,
            })
        },
        |timeline, progress| finish(&p, &tools, timeline, preset, progress),
        progress,
    )?;
    Ok(file.output)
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
    use rightkit_timeline::Fps;

    use super::*;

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
