//! The render plan: checks a project folder and computes what a render will do. It renders nothing.
//!
//! The plan takes the root element's `data-width`, `data-height` and `data-duration` (seconds), and
//! refuses any size the renderer refuses: width and height must be in [`SIZE_RANGE`] (16 to 7680).
//! Every path the project names is judged by text first, then contained in the project folder.

use super::path::{
    is_bundled_gsap, is_network_or_device, is_remote, real_inside, refuse_network, resolve_inside,
};
use super::scan::{parse_tags, Tag};
use super::{
    int_field, slugify, str_field, text, ProjectConfig, ProjectError, DEFAULT_ENTRY, DEFAULT_FPS,
    DEFAULT_QUALITY, DEFAULT_WORKERS, FPS_RANGE, MAX_DURATION_S, QUALITIES, SIZE_RANGE,
    WORKERS_RANGE,
};
use crate::composition::{CompositionDoc, MAX_FRAMES};
use serde::Serialize;
use serde_json::Value;
use std::ops::RangeInclusive;
use std::path::PathBuf;

/// A plan request. Build it with [`PlanRequest::from_value`] from the caller's JSON.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanRequest {
    /// The project folder. Required; must be a local, existing folder.
    pub project_dir: Option<String>,
    /// The HTML entry inside the folder. Defaults to `index.html`.
    pub entry_file: Option<String>,
    /// Name for the output; defaults to the folder name.
    pub project_slug: Option<String>,
    pub fps: Option<u64>,
    pub workers: Option<u64>,
    pub quality: Option<String>,
}

impl PlanRequest {
    /// Reads the caller's JSON object. Text fields that are not strings are absent, as the app read
    /// them. `fps` and `workers` must be integers when given, else `invalid_input`; their ranges are
    /// checked by [`plan`].
    pub fn from_value(input: &Value) -> Result<Self, ProjectError> {
        Ok(Self {
            project_dir: str_field(input, "project_dir"),
            entry_file: str_field(input, "entry_file"),
            project_slug: str_field(input, "project_slug"),
            fps: int_field(input, "fps")?,
            workers: int_field(input, "workers")?,
            quality: str_field(input, "quality"),
        })
    }
}

/// The first problem with an audio clip's numbers, by attribute name. A value must be finite and not
/// negative: NaN and infinity are not times or volumes.
fn audio_problem(c: &AudioClip) -> Option<&'static str> {
    let bad = |v: f64| !v.is_finite() || v < 0.0;
    if bad(c.start) {
        Some("data-start")
    } else if c.duration.is_some_and(bad) {
        Some("data-duration")
    } else if bad(c.media_start) {
        Some("data-media-start")
    } else if bad(c.volume) {
        Some("data-volume")
    } else {
        None
    }
}

/// An `<audio>` element the render mixes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AudioClip {
    pub src: String,
    pub start: f64,
    pub duration: Option<f64>,
    pub media_start: f64,
    pub volume: f64,
}

/// What a render of the project will do.
#[derive(Debug, Clone, Serialize)]
pub struct RenderPlan {
    /// True when the project's scaffolded `meta.json` marks it transparent.
    pub alpha: bool,
    pub project_slug: String,
    pub project_dir: String,
    pub entry_file: String,
    pub entry_path: String,
    pub composition_id: String,
    pub width: u32,
    pub height: u32,
    pub duration_s: f64,
    pub fps: u32,
    pub quality: String,
    pub workers: u32,
    pub frame_count: u64,
    /// Elements that carry a `data-start` and a `data-track-index`.
    pub clips: usize,
    pub audio: Vec<AudioClip>,
    pub sub_compositions: Vec<String>,
    pub warnings: Vec<String>,
    /// The composition document the renderer runs: one `html` layer over the whole duration.
    pub document: CompositionDoc,
}

/// Validates the project named by `req` and returns its render plan.
pub fn plan(req: &PlanRequest, cfg: &ProjectConfig) -> Result<RenderPlan, ProjectError> {
    let dir_raw = text(&req.project_dir)
        .ok_or_else(|| ProjectError::InvalidInput("project_dir is required".into()))?;
    refuse_network("project_dir", dir_raw)?;
    let dir = PathBuf::from(dir_raw);
    if !dir.is_dir() {
        return Err(ProjectError::ProjectMissing(dir_raw.to_string()));
    }
    // Containment is checked against the real folder: a link inside it may point out.
    let root_real = dir
        .canonicalize()
        .map_err(|_| ProjectError::ProjectMissing(dir_raw.to_string()))?;
    // A path the project names, if it is a file that really lies inside the folder.
    let local =
        |rel: &str| resolve_inside(&dir, rel).filter(|p| p.is_file() && real_inside(&root_real, p));

    let entry_raw = text(&req.entry_file).unwrap_or(DEFAULT_ENTRY);
    let entry_invalid = || {
        ProjectError::InvalidEntry("entry_file must be a relative path inside project_dir".into())
    };
    if is_network_or_device(entry_raw) {
        return Err(entry_invalid());
    }
    let entry = entry_raw.replace('\\', "/");
    if !entry.to_ascii_lowercase().ends_with(".html") {
        return Err(ProjectError::InvalidEntry(
            "entry_file must be an HTML file".into(),
        ));
    }
    let entry_path = resolve_inside(&dir, &entry).ok_or_else(entry_invalid)?;
    if !entry_path.is_file() {
        return Err(ProjectError::EntryMissing(entry_path.display().to_string()));
    }
    if !real_inside(&root_real, &entry_path) {
        return Err(entry_invalid());
    }

    let fps = in_range("fps", req.fps, DEFAULT_FPS, FPS_RANGE)?;
    let workers = in_range("workers", req.workers, DEFAULT_WORKERS, WORKERS_RANGE)?;
    let quality = text(&req.quality).unwrap_or(DEFAULT_QUALITY);
    if !QUALITIES.contains(&quality) {
        return Err(ProjectError::InvalidQuality);
    }

    let html = std::fs::read_to_string(&entry_path)?;
    let tags = parse_tags(&html);
    let root = tags
        .iter()
        .find(|t| {
            t.attrs.contains_key("data-composition-id")
                && !t.attrs.contains_key("data-composition-src")
        })
        .ok_or(ProjectError::NoComposition)?;
    let composition_id = root
        .attrs
        .get("data-composition-id")
        .cloned()
        .unwrap_or_default();
    let width = num(root, "data-width").unwrap_or(1920.0) as u32;
    let height = num(root, "data-height").unwrap_or(1080.0) as u32;
    let duration = num(root, "data-duration").ok_or(ProjectError::NoDuration)?;
    if !duration.is_finite() || duration <= 0.0 || duration > MAX_DURATION_S {
        return Err(ProjectError::InvalidDuration);
    }
    if !SIZE_RANGE.contains(&width) || !SIZE_RANGE.contains(&height) {
        return Err(ProjectError::InvalidSize);
    }
    let frame_count = (duration * fps as f64).ceil() as u64;
    if frame_count > MAX_FRAMES {
        return Err(ProjectError::TooLong {
            frames: frame_count,
            max: MAX_FRAMES,
        });
    }

    let mut warnings: Vec<String> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut clips = 0usize;
    let mut audio = Vec::new();
    let mut videos = 0usize;
    let mut subs = Vec::new();
    for t in &tags {
        if t.attrs.contains_key("data-start") && t.attrs.contains_key("data-track-index") {
            clips += 1;
        }
        match t.name.as_str() {
            "script" => {
                if let Some(src) = t.attrs.get("src") {
                    if is_remote(src) && !is_bundled_gsap(src) {
                        warnings.push(format!(
                            "remote script {src} needs network and is not bundled"
                        ));
                    } else if !is_remote(src) && local(src).is_none() {
                        errors.push(format!("script not found in project: {src}"));
                    }
                }
            }
            "audio" | "video" => {
                let Some(src) = t.attrs.get("src") else {
                    continue;
                };
                if t.name == "video" {
                    videos += 1;
                }
                if is_remote(src) {
                    warnings.push(format!("remote media {src} is not rendered"));
                    continue;
                }
                if local(src).is_none() {
                    errors.push(format!("{} not found in project: {src}", t.name));
                } else if t.name == "audio" {
                    let clip = AudioClip {
                        src: src.clone(),
                        start: num(t, "data-start").unwrap_or(0.0),
                        duration: num(t, "data-duration"),
                        media_start: num(t, "data-media-start").unwrap_or(0.0),
                        volume: num(t, "data-volume").unwrap_or(1.0),
                    };
                    match audio_problem(&clip) {
                        Some(attr) => errors.push(format!(
                            "audio {src} has a {attr} that is not a finite number of zero or more"
                        )),
                        None => audio.push(clip),
                    }
                }
            }
            _ => {}
        }
        if let Some(src) = t.attrs.get("data-composition-src") {
            if local(src).is_some() {
                subs.push(src.clone());
            } else {
                errors.push(format!("sub-composition not found in project: {src}"));
            }
        }
        if t.attrs.contains_key("data-start")
            && !t.attrs.contains_key("data-duration")
            && matches!(t.name.as_str(), "div" | "img" | "section")
        {
            warnings.push(format!(
                "clip {} has no data-duration",
                t.attrs.get("id").map(String::as_str).unwrap_or("(no id)")
            ));
        }
    }
    if !errors.is_empty() {
        return Err(ProjectError::InvalidProject(errors.join("; ")));
    }
    if videos > 0 {
        warnings.push(
            "embedded <video> frames are seeked, but their own soundtrack is not mixed; add a separate <audio>"
                .into(),
        );
    }

    let fallback = cfg.fallback_slug.as_str();
    let folder_name = dir.file_name().and_then(|n| n.to_str()).unwrap_or(fallback);
    let slug = slugify(text(&req.project_slug).unwrap_or(folder_name), fallback);

    // Alpha comes from the scaffolded meta.json (templates marked alpha); absent means opaque.
    let meta = dir.join(super::scaffold::META_FILE);
    let alpha = Some(meta)
        .filter(|m| real_inside(&root_real, m))
        .and_then(|m| std::fs::read(m).ok())
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|m| m.get("alpha").and_then(|v| v.as_bool()))
        .unwrap_or(false);

    let project_dir = dir.to_string_lossy().into_owned();
    let document = CompositionDoc::from_html(&project_dir, &entry, fps, width, height, frame_count);
    Ok(RenderPlan {
        alpha,
        project_slug: slug,
        project_dir,
        entry_file: entry.clone(),
        entry_path: entry_path.to_string_lossy().into_owned(),
        composition_id,
        width,
        height,
        duration_s: duration,
        fps,
        quality: quality.to_string(),
        workers,
        frame_count,
        clips,
        audio,
        sub_compositions: subs,
        warnings,
        document,
    })
}

/// A numeric attribute of `tag`, if present and a number.
fn num(tag: &Tag, key: &str) -> Option<f64> {
    tag.attrs
        .get(key)
        .and_then(|v| v.trim().parse::<f64>().ok())
}

/// The request's integer, or `default` when absent; refused when outside `range`.
fn in_range(
    key: &str,
    value: Option<u64>,
    default: u32,
    range: RangeInclusive<u32>,
) -> Result<u32, ProjectError> {
    let Some(n) = value else {
        return Ok(default);
    };
    let (lo, hi) = (*range.start(), *range.end());
    if n < lo as u64 || n > hi as u64 {
        return Err(ProjectError::InvalidInput(format!(
            "{key} must be between {lo} and {hi}"
        )));
    }
    Ok(n as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const ROOT_OK: &str = r#"<div data-composition-id="main" data-width="1280" data-height="720" data-duration="2"></div>"#;

    fn cfg() -> ProjectConfig {
        ProjectConfig {
            projects_root: PathBuf::from("/unused"),
            fallback_slug: "video".into(),
        }
    }

    /// A folder holding `index.html` with `html`.
    fn project(html: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.html"), html).unwrap();
        dir
    }

    fn req(dir: &Path) -> PlanRequest {
        PlanRequest {
            project_dir: Some(dir.to_string_lossy().into_owned()),
            ..Default::default()
        }
    }

    fn refusal(html: &str, r: PlanRequest) -> String {
        let dir = project(html);
        let r = PlanRequest {
            project_dir: r
                .project_dir
                .or_else(|| Some(dir.path().to_string_lossy().into_owned())),
            ..r
        };
        match plan(&r, &cfg()) {
            Err(e) => e.code().to_string(),
            Ok(_) => "accepted".into(),
        }
    }

    #[test]
    fn a_valid_project_plans_its_size_duration_and_one_html_layer() {
        let dir = project(ROOT_OK);
        let p = plan(&req(dir.path()), &cfg()).unwrap();
        assert_eq!((p.width, p.height), (1280, 720));
        assert_eq!(p.fps, DEFAULT_FPS);
        assert_eq!(p.frame_count, 60);
        assert_eq!(p.composition_id, "main");
        assert_eq!(p.document.layers.len(), 1);
        assert_eq!(p.document.layers[0].template, "html");
        assert_eq!(p.document.layers[0].end_frame, 60);
        assert_eq!(p.entry_file, "index.html");
        assert!(!p.alpha);
    }

    #[test]
    fn a_size_below_the_renderer_minimum_is_refused_and_the_minimum_passes() {
        let fifteen = r#"<div data-composition-id="m" data-width="15" data-height="720" data-duration="1"></div>"#;
        assert_eq!(refusal(fifteen, PlanRequest::default()), "invalid_size");
        let sixteen = r#"<div data-composition-id="m" data-width="16" data-height="16" data-duration="1"></div>"#;
        assert_eq!(refusal(sixteen, PlanRequest::default()), "accepted");
        let over = r#"<div data-composition-id="m" data-width="7681" data-height="16" data-duration="1"></div>"#;
        assert_eq!(refusal(over, PlanRequest::default()), "invalid_size");
    }

    #[test]
    fn fps_and_workers_outside_their_ranges_are_refused() {
        let dir = project(ROOT_OK);
        for (fps, workers) in [
            (Some(0), None),
            (Some(121), None),
            (None, Some(0)),
            (None, Some(17)),
        ] {
            let r = PlanRequest {
                fps,
                workers,
                ..req(dir.path())
            };
            assert_eq!(plan(&r, &cfg()).unwrap_err().code(), "invalid_input");
        }
    }

    #[test]
    fn an_unknown_quality_is_refused() {
        let dir = project(ROOT_OK);
        let r = PlanRequest {
            quality: Some("ultra".into()),
            ..req(dir.path())
        };
        assert_eq!(plan(&r, &cfg()).unwrap_err().code(), "invalid_quality");
    }

    #[test]
    fn a_network_or_device_project_folder_is_refused_before_it_is_read() {
        for raw in [
            "//server/share/project",
            r"\\server\share\project",
            r"\\?\UNC\s\p",
        ] {
            let r = PlanRequest {
                project_dir: Some(raw.into()),
                ..Default::default()
            };
            assert_eq!(
                plan(&r, &cfg()).unwrap_err().code(),
                "network_path",
                "{raw}"
            );
        }
    }

    #[test]
    fn a_rooted_or_parent_entry_is_refused() {
        let dir = project(ROOT_OK);
        for entry in [
            "/index.html",
            r"\index.html",
            "../index.html",
            "sub/../../index.html",
            "//s/x.html",
        ] {
            let r = PlanRequest {
                entry_file: Some(entry.into()),
                ..req(dir.path())
            };
            assert_eq!(
                plan(&r, &cfg()).unwrap_err().code(),
                "invalid_entry",
                "{entry}"
            );
        }
    }

    #[test]
    fn a_sub_composition_on_a_network_path_is_not_read() {
        let html = r#"<div data-composition-id="m" data-duration="1"><div data-composition-src="//server/share/x.html"></div></div>"#;
        assert_eq!(refusal(html, PlanRequest::default()), "invalid_project");
    }

    #[test]
    fn a_remote_gsap_script_is_not_warned_about_and_another_remote_script_is() {
        let html = r#"<div data-composition-id="m" data-duration="1"></div>
<script src="https://cdn.example/gsap/3.12/gsap.min.js"></script>
<script src="https://cdn.example/other.js"></script>"#;
        let dir = project(html);
        let p = plan(&req(dir.path()), &cfg()).unwrap();
        assert_eq!(p.warnings.len(), 1, "{:?}", p.warnings);
        assert!(p.warnings[0].contains("other.js"));
    }

    #[test]
    fn a_clip_without_a_duration_is_warned_and_clips_are_counted() {
        let html = r#"<div data-composition-id="m" data-duration="1">
<div id="a" data-start="0" data-track-index="1"></div></div>"#;
        let dir = project(html);
        let p = plan(&req(dir.path()), &cfg()).unwrap();
        assert_eq!(p.clips, 1);
        assert_eq!(p.warnings, vec!["clip a has no data-duration".to_string()]);
    }

    #[test]
    fn a_missing_duration_and_an_over_long_composition_are_refused() {
        assert_eq!(
            refusal(
                r#"<div data-composition-id="m"></div>"#,
                PlanRequest::default()
            ),
            "no_duration"
        );
        let long = r#"<div data-composition-id="m" data-duration="3600"></div>"#;
        let r = PlanRequest {
            fps: Some(120),
            ..Default::default()
        };
        assert_eq!(refusal(long, r), "too_long");
    }

    #[test]
    fn the_slug_falls_back_to_the_folder_name_then_the_configured_fallback() {
        let dir = project(ROOT_OK);
        let p = plan(&req(dir.path()), &cfg()).unwrap();
        assert_eq!(
            p.project_slug,
            slugify(dir.path().file_name().unwrap().to_str().unwrap(), "video")
        );
    }

    /// A plan accepts only what the renderer accepts, so the ranges must be the same values.
    #[cfg(feature = "encode")]
    #[test]
    fn the_plan_ranges_equal_the_renderer_ranges() {
        assert_eq!(FPS_RANGE, crate::render::FPS_RANGE);
        assert_eq!(SIZE_RANGE, crate::render::SIZE_RANGE);
    }

    #[test]
    fn a_text_field_of_the_wrong_type_is_absent_and_a_non_integer_fps_is_invalid_input() {
        let dir = project(ROOT_OK);
        let path = dir.path().to_string_lossy().into_owned();
        let r = PlanRequest::from_value(&serde_json::json!({"project_dir": path, "quality": 5}))
            .unwrap();
        assert_eq!(r.quality, None);
        assert_eq!(plan(&r, &cfg()).unwrap().quality, "draft");
        let fps = PlanRequest::from_value(&serde_json::json!({"fps": "30"}));
        assert_eq!(fps.unwrap_err().code(), "invalid_input");
        let null = PlanRequest::from_value(&serde_json::json!({"fps": null})).unwrap();
        assert_eq!(null.fps, None);
    }

    #[test]
    fn an_audio_clip_or_duration_that_is_not_a_finite_non_negative_number_is_refused() {
        for attr in [
            r#"data-volume="-1""#,
            r#"data-start="NaN""#,
            r#"data-duration="inf""#,
            r#"data-media-start="-0.5""#,
        ] {
            let html = format!(
                r#"<div data-composition-id="m" data-duration="1"></div><audio src="a.wav" {attr}></audio>"#
            );
            let dir = project(&html);
            std::fs::write(dir.path().join("a.wav"), "x").unwrap();
            assert_eq!(
                plan(&req(dir.path()), &cfg()).unwrap_err().code(),
                "invalid_project",
                "{attr}"
            );
        }
        let zero = r#"<div data-composition-id="m" data-duration="1"></div><audio src="a.wav" data-volume="0"></audio>"#;
        let dir = project(zero);
        std::fs::write(dir.path().join("a.wav"), "x").unwrap();
        assert_eq!(plan(&req(dir.path()), &cfg()).unwrap().audio.len(), 1);
        assert_eq!(
            refusal(
                r#"<div data-composition-id="m" data-duration="NaN"></div>"#,
                PlanRequest::default()
            ),
            "invalid_duration"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_that_leads_out_of_the_folder_is_refused() {
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.html");
        std::fs::write(&secret, ROOT_OK).unwrap();
        let dir = project(ROOT_OK);
        std::os::unix::fs::symlink(&secret, dir.path().join("link.html")).unwrap();
        let r = PlanRequest {
            entry_file: Some("link.html".into()),
            ..req(dir.path())
        };
        assert_eq!(plan(&r, &cfg()).unwrap_err().code(), "invalid_entry");
        let html = r#"<div data-composition-id="m" data-duration="1"></div><script src="lib.js"></script>"#;
        let dir2 = project(html);
        std::os::unix::fs::symlink(&secret, dir2.path().join("lib.js")).unwrap();
        assert_eq!(
            plan(&req(dir2.path()), &cfg()).unwrap_err().code(),
            "invalid_project"
        );
    }
}
