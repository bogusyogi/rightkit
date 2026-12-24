//! Engine methods `qa.run`, `qa.list` and `package.build` (feature `engine-commands`). Each takes
//! the JSON params of its method and returns the JSON result; the host engine routes method names
//! to them.

use std::path::{Path, PathBuf};

use rightkit_engine_host::env::Env;
use rightkit_transcribe::{NoService, Options, Report, TranscribeError};
use rightkit_video_project::engine::{audible_ranges, bad, io_err, load_transcript, media_tools};
use rightkit_video_project::{Access, Project, ProjectError};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::project_paths::link_leading_out;
use crate::render_qa::files::{list_reports, newest_render, sidecar_captions};
use crate::render_qa::package::MANIFEST_FILE;
use crate::render_qa::retranscribe::CHECK_ID;
use crate::render_qa::{
    package_render, qa_gate, qa_gate_with_retranscription, retranscription_check, run_qa,
    PackageRequest, Platform, QaError, QaExpect, QaSpec, QaTools, RetranscribeError,
    RetranscribeExpect, Retranscriber, Retranscription, SocialMetadata,
};

/// [`Retranscriber`] over the shared speech service (`rightkit-transcribe`). The application
/// supplies its run settings and its words.
pub struct ServiceRetranscriber {
    /// The run's settings, built for each call.
    pub options: fn() -> Options,
    /// The reason when no speech service can be reached.
    pub no_service: fn(NoService) -> String,
    /// The reason for any other failure.
    pub failed: fn(&TranscribeError) -> String,
    /// [`Retranscriber::unavailable_reason`].
    pub unavailable_reason: &'static str,
}

impl Retranscriber for ServiceRetranscriber {
    fn retranscribe(
        &self,
        ffmpeg: &Path,
        render: &Path,
    ) -> Result<Retranscription, RetranscribeError> {
        match rightkit_transcribe::transcribe(render, ffmpeg, &(self.options)()) {
            Ok((transcript, report)) => Ok(Retranscription {
                words: transcript.words.iter().map(|w| w.text.clone()).collect(),
                engine: engine_evidence(&report),
            }),
            Err(TranscribeError::NoService(why)) => {
                Err(RetranscribeError::Unavailable((self.no_service)(why)))
            }
            Err(e) => Err(RetranscribeError::Failed((self.failed)(&e))),
        }
    }

    fn unavailable_reason(&self) -> &str {
        self.unavailable_reason
    }
}

/// What a QA report records about the engine that re-transcribed the render.
fn engine_evidence(report: &Report) -> Value {
    json!({
        "in_process": false,
        "via": "heardright",
        "model_id": report.model_id,
        "model_revision": report.model_revision,
        "backend": report.backend,
        "vad_backend": report.vad_backend.name(),
        "vad_fallback_reason": report.vad_fallback_reason,
        "audio_ms": report.audio_ms,
    })
}

/// What the application supplies.
pub struct QaHost<'a> {
    /// Builds the [`QaTools`] (critic binary, package staging prefix) from ffmpeg and ffprobe.
    pub qa_tools: fn(PathBuf, PathBuf) -> Result<QaTools, QaError>,
    /// The speech engine behind `qa.run`'s `retranscribe` param.
    pub retranscriber: &'a dyn Retranscriber,
    /// The QA preset `qa.run` judges under when the params name none.
    pub default_preset: &'a str,
    /// The refusal when no render was named and `renders/` holds none.
    pub no_render: &'a str,
}

fn latest(project_dir: &Path, host: &QaHost<'_>) -> Result<PathBuf, ProjectError> {
    newest_render(project_dir)
        .map_err(io_err("reading renders".into()))?
        .ok_or_else(|| bad(host.no_render))
}

/// The text of a captions file, sidecar or caller-named. It is quoted into responses and reports,
/// so a link inside the project never leads this read outside it.
fn read_captions(project_dir: &Path, path: PathBuf) -> Result<String, ProjectError> {
    let link = link_leading_out(project_dir, &path)
        .map_err(io_err(format!("reading {}", path.display())))?;
    if let Some(link) = link {
        return Err(bad(format!(
            "captions {} not read: {} is a link that leads outside the project",
            path.display(),
            link.display()
        )));
    }
    std::fs::read_to_string(&path).map_err(io_err(format!("reading {}", path.display())))
}

/// The words the edit keeps, in output order: each audible placement's transcript words,
/// mapped onto the output by the same window rule the caption builder uses.
fn kept_transcript_words(p: &Project) -> Result<Vec<String>, ProjectError> {
    let mut parts: Vec<(u64, Vec<String>)> = Vec::new();
    for (sid, rs) in audible_ranges(p.timeline()) {
        let t = load_transcript(p, &sid)?;
        for r in rs {
            let words = rightkit_transcript::words_from_transcript(&t, |ms| {
                (ms >= r.in_ms && ms < r.out_ms).then(|| r.out_off_ms + (ms - r.in_ms))
            });
            parts.push((r.out_off_ms, words.into_iter().map(|w| w.text).collect()));
        }
    }
    parts.sort_by_key(|(off, _)| *off);
    Ok(parts.into_iter().flat_map(|(_, w)| w).collect())
}

/// `qa.run`: judges a render (the newest one unless named) against the project timeline. A dry
/// run probes everything and writes no report or receipt.
pub fn m_qa_run(
    dir: &Path,
    params: &Value,
    env: &Env,
    dry_run: bool,
    host: &QaHost<'_>,
) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        render: Option<PathBuf>,
        preset: Option<String>,
        /// The SRT judged with the render. Without it, the SRT beside the render is used.
        captions: Option<PathBuf>,
        /// Adds the `speech.retranscription` check (expected words from the kept transcript).
        /// Off by default: it transcribes the render.
        retranscribe: Option<bool>,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let p = Project::open(dir, Access::Read)?;
    let render = match q.render {
        Some(r) => r,
        None => latest(&p.dir, host)?,
    };
    // An explicit `captions` path wins; otherwise the sidecar. Both are reported as judged.
    let captions_path = q.captions.or_else(|| sidecar_captions(&render));
    let captions_judged = captions_path
        .as_ref()
        .map(|path| path.display().to_string());
    let captions_srt = captions_path
        .map(|path| read_captions(&p.dir, path))
        .transpose()?;
    let tools = media_tools(env)?;
    let qa_tools = (host.qa_tools)(tools.ffmpeg.clone(), tools.ffprobe.clone())
        .map_err(|e| bad(e.to_string()))?;
    let preset_name = q.preset.unwrap_or_else(|| host.default_preset.to_string());
    let spec = QaSpec::preset(&preset_name).map_err(|e| bad(e.to_string()))?;
    let expect = QaExpect {
        captions_srt,
        ..QaExpect::from_timeline(p.timeline())
    };
    let speech = if q.retranscribe.unwrap_or(false) {
        Some(RetranscribeExpect {
            kept_words: kept_transcript_words(&p)?,
            max_word_errors: 0,
        })
    } else {
        None
    };
    if dry_run {
        let mut report =
            run_qa(&qa_tools, &render, &spec, &expect).map_err(|e| bad(e.to_string()))?;
        if let Some(speech) = &speech {
            let check = retranscription_check(&tools.ffmpeg, &render, host.retranscriber, speech);
            report = report.with_check(check);
        }
        // Null unless requested: the report's own entry then only says it was not.
        let ran = speech.as_ref().and_then(|_| report.check(CHECK_ID));
        let retranscription = serde_json::to_value(ran).unwrap_or(Value::Null);
        return Ok(json!({
            "dry_run": true,
            "status": report.status,
            "render": render.display().to_string(),
            "captions": captions_judged,
            "retranscription": retranscription,
            "report": report,
        }));
    }
    let outcome = match &speech {
        Some(speech) => qa_gate_with_retranscription(
            dir,
            &qa_tools,
            &tools.ffmpeg,
            &render,
            &spec,
            &expect,
            host.retranscriber,
            speech,
        ),
        None => qa_gate(dir, &qa_tools, &render, &spec, &expect),
    }
    .map_err(|e| bad(e.to_string()))?;
    let ran = speech.as_ref().and_then(|_| outcome.report.check(CHECK_ID));
    let retranscription = serde_json::to_value(ran).unwrap_or(Value::Null);
    Ok(json!({
        "status": outcome.report.status,
        "render": render.display().to_string(),
        "captions": captions_judged,
        "retranscription": retranscription,
        "report": outcome.report,
        "receipt": outcome.receipt,
    }))
}

/// A packaging refusal or failure keeps the library's stable code and message.
/// [`ProjectError`] has no QA variant, so the code leads the message under `bad_input`.
fn package_error(e: QaError) -> ProjectError {
    bad(format!("{}: {e}", e.code()))
}

/// `package.build`: the platform package of a render whose QA passed, in `exports/<platform>`.
pub fn m_package_build(
    dir: &Path,
    params: &Value,
    env: &Env,
    dry_run: bool,
    host: &QaHost<'_>,
) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        render: Option<PathBuf>,
        platform: String,
        #[serde(default)]
        title: String,
        #[serde(default)]
        description: String,
        #[serde(default)]
        tags: Vec<String>,
        thumbnail_ms: Option<i64>,
        /// The SRT packaged with the video. Without it, the SRT beside the render is used.
        captions: Option<PathBuf>,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let platform = Platform::parse(&q.platform).map_err(|_| {
        let valid: Vec<&str> = Platform::ALL.into_iter().map(|p| p.id()).collect();
        bad(format!(
            "unknown platform {}; valid platforms: {}",
            q.platform,
            valid.join(", ")
        ))
    })?;
    let p = Project::open(dir, Access::Read)?;
    // A bare file name names a render in `renders/`; a path is used as given.
    let render = match q.render {
        Some(r) if r.components().count() == 1 => p.dir.join("renders").join(r),
        Some(r) => r,
        None => latest(&p.dir, host)?,
    };
    let output_dir = p.dir.join("exports").join(platform.id());
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {
                "command": "package.build",
                "platform": platform.id(),
                "render": render.display().to_string(),
                "output_dir": output_dir.display().to_string(),
            },
        }));
    }
    // The SRT the package carries is the text QA checks against (hashed as bytes).
    let captions_srt = q
        .captions
        .or_else(|| sidecar_captions(&render))
        .map(|path| read_captions(&p.dir, path))
        .transpose()?;
    let tools = media_tools(env)?;
    let qa_tools =
        (host.qa_tools)(tools.ffmpeg.clone(), tools.ffprobe.clone()).map_err(package_error)?;
    let req = PackageRequest {
        project_dir: p.dir.clone(),
        render: render.clone(),
        platform,
        metadata: SocialMetadata {
            title: q.title,
            description: q.description,
            tags: q.tags,
        },
        captions_srt,
        out_dir: None,
        thumbnail_ms: q.thumbnail_ms,
        zip: false,
    };
    let out = package_render(&qa_tools, &req).map_err(package_error)?;
    Ok(json!({
        "status": "packaged",
        "platform": platform.id(),
        "manifest": out.dir.join(MANIFEST_FILE).display().to_string(),
        "files": out.manifest.files,
        "render": render.display().to_string(),
    }))
}

/// `qa.list`: the project's persisted QA verdicts ([`list_reports`]).
pub fn m_qa_list(dir: &Path) -> Result<Value, ProjectError> {
    let reports = list_reports(dir).map_err(io_err("reading qa".into()))?;
    Ok(json!({"reports": reports}))
}
