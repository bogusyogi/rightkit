//! `captions.preview`: a PNG swatch of a caption style on a source's representative frame, drawn
//! with the same style catalogue, safe zones and `drawtext` pipeline as a render.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rightkit_captions::{Emphasis, FontFace, SafeZoneCatalog, StyleCatalog, TimedWord};
use rightkit_engine_host::env::Env;
use rightkit_ffmpeg::FfmpegCommand;
use rightkit_timeline::{Fps, Ticks, TitleAssets};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::engine::{
    analysis_dir, bad, find_source, media_tools, project_font, read_transcript, settings_object,
    title_font, transcript_path,
};
use crate::render::{caption_zone_id, parse_preset};
use crate::worker::capture_ffmpeg;
use crate::{Access, MediaTools, Project, ProjectError};

/// The host's default look and the sentence shown when no source has a transcript.
#[derive(Debug, Clone, Copy)]
pub struct PreviewDefaults<'a> {
    pub style: &'a str,
    pub sample: &'a str,
}

/// The first sentence of the first transcript, rebased to start at 200 ms keeping real word
/// timing; without one, `fallback`.
fn sample_words(dir: &Path, fallback: &str) -> Vec<TimedWord> {
    if let Ok(p) = Project::open(dir, Access::Read) {
        for r in &p.meta.sources {
            let path = transcript_path(dir, r.id.as_str());
            if !path.is_file() {
                continue;
            }
            if let Ok(t) = read_transcript(&path) {
                let mut words: Vec<TimedWord> = t
                    .words
                    .iter()
                    .take_while(|w| !w.text.ends_with(['.', '?', '!']))
                    .chain(t.words.iter().find(|w| w.text.ends_with(['.', '?', '!'])))
                    .take(9)
                    .map(|w| TimedWord::new(&w.text, w.start_ms, w.end_ms))
                    .collect();
                if words.len() >= 2 {
                    let base = words[0].start_ms;
                    for w in &mut words {
                        let start = w.start_ms - base + 200;
                        w.end_ms = (w.end_ms - base + 200).max(start + 1);
                        w.start_ms = start;
                    }
                    return words;
                }
            }
        }
    }
    fallback
        .split_whitespace()
        .enumerate()
        .map(|(i, t)| TimedWord::new(t, 200 + i as u64 * 500, 200 + i as u64 * 500 + 420))
        .collect()
}

const FFMPEG_TIMEOUT: Duration = Duration::from_secs(60);

/// A preview's own folder for its caption text and frame, so two previews running at once never
/// write the same file. Removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(under: &Path) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        Self(under.join(format!(".preview-{}-{n}", std::process::id())))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The frame of `media` at the midpoint of `duration_ms`, written to `out`.
fn grab_frame(tools: &MediaTools, media: &Path, duration_ms: i64, out: &Path) -> bool {
    let at = (duration_ms / 2).max(0) as f64 / 1000.0;
    let mut cmd = FfmpegCommand::new();
    cmd.texts(["-v", "error", "-y", "-ss", &format!("{at:.3}")])
        .input(media)
        .texts(["-frames:v", "1"])
        .path(out);
    capture_ffmpeg(&tools.ffmpeg, &cmd, FFMPEG_TIMEOUT)
        .map(|ran| ran.status.success() && out.is_file())
        .unwrap_or(false)
}

/// `captions.preview {dir, style?, preset?, source?}`: a PNG swatch under `analysis/`. `style`
/// defaults to `settings.caption_style`, then the host's default; `preset` accepts a preset name
/// or an aspect ("9:16" is reels). Drawn on the source's midpoint frame, else a neutral card.
pub fn m_captions_preview(
    dir: &Path,
    params: &Value,
    env: &Env,
    defaults: PreviewDefaults<'_>,
    dry_run: bool,
) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        style: Option<String>,
        preset: Option<String>,
        source: Option<String>,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let settings = Value::Object(settings_object(&dir.join("settings.json")).unwrap_or_default());
    let style_id = q
        .style
        .or_else(|| {
            settings
                .get("caption_style")
                .and_then(Value::as_str)
                .map(String::from)
        })
        .unwrap_or_else(|| defaults.style.into());
    let preset_name = match q.preset.as_deref() {
        Some("16:9") => "youtube",
        Some("1:1") => "square",
        Some("9:16") | None => "reels",
        Some(p) => p,
    };
    let preset = parse_preset(preset_name)?;

    let styles = StyleCatalog::with_project(dir).map_err(bad)?;
    let style = styles
        .get(&style_id)
        .ok_or_else(|| bad(format!("unknown caption style {style_id:?}")))?;
    let zones = SafeZoneCatalog::builtin();
    let zone = zones
        .get(caption_zone_id(preset))
        .ok_or_else(|| bad(format!("no safe zone for preset {}", preset.name())))?;

    let font = project_font(env, dir)?
        .or_else(|| title_font(env))
        .filter(|f| f.is_file())
        .ok_or_else(|| {
            ProjectError::MediaToolMissing(
                "caption preview needs the engine font (runtime/fonts)".into(),
            )
        })?;
    let face = FontFace::parse(
        std::fs::read(&font)
            .map_err(|e| ProjectError::io(format!("reading font {}", font.display()), e))?,
    )
    .map_err(|e| bad(e.to_string()))?;
    // Half the preset's pixel size; fonts and boxes scale with it.
    let (w, h) = (preset.width() as i64 / 2, preset.height() as i64 / 2);
    let words = sample_words(dir, defaults.sample);
    let cues = rightkit_captions::styled::build_styled_cues_with_font(
        &words,
        style,
        &styles,
        zone,
        w,
        h,
        Some(&face),
    )
    .map_err(bad)?;
    let span_end = words.iter().map(|x| x.end_ms).max().unwrap_or(0) + 400;
    let fps = Fps::new(30, 1).map_err(|e| bad(e.to_string()))?;
    let preview_ms = words
        .first()
        .map(|word| word.start_ms + (word.end_ms - word.start_ms) / 2)
        .unwrap_or(200);
    let preview_frame = fps.ticks_to_frame(Ticks::from_millis(preview_ms as i64));
    let target = rightkit_captions::CaptionTarget {
        width: w,
        height: h,
        fps,
        total_frames: fps.ticks_to_frame(Ticks::from_millis(span_end.max(1_000) as i64)),
    };

    let out_dir = analysis_dir(dir);
    let scratch = Scratch::new(&out_dir);
    let text_dir = scratch.0.join("text");
    let frame_path = scratch.0.join("frame.png");
    let out_path: PathBuf =
        out_dir.join(format!("caption-preview-{style_id}-{}.png", preset.name()));
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {"command": "captions.preview", "output": out_path.display().to_string()},
        }));
    }
    std::fs::create_dir_all(&text_dir).map_err(|e| bad(format!("create preview dir: {e}")))?;
    let assets = TitleAssets {
        font: &font,
        text_dir: &text_dir,
    };
    let (filters, files) = rightkit_captions::styled::styled_caption_filters_with_font(
        &words,
        &cues,
        style,
        zone,
        &Emphasis::default(),
        &target,
        &assets,
        Some(&face),
    )
    .map_err(|e| bad(format!("caption preview layout failed: {e}")))?;
    for f in &files {
        rightkit_fs::atomic_write(&f.path, f.content.as_bytes())
            .map_err(|e| bad(format!("write {}: {e}", f.path.display())))?;
    }

    let tools = media_tools(env)?;
    // Background: the named source's midpoint frame (scaled and cropped to fill), else a
    // neutral card.
    let p = Project::open(dir, Access::Read).ok();
    let bg = q
        .source
        .as_deref()
        .and_then(|s| p.as_ref().and_then(|p| find_source(p, s).ok().cloned()))
        .or_else(|| {
            p.as_ref().and_then(|p| {
                p.meta
                    .sources
                    .iter()
                    .find(|r| {
                        p.timeline()
                            .source(&r.id)
                            .is_some_and(|s| s.video.is_some())
                    })
                    .cloned()
            })
        })
        .and_then(|r| p.as_ref().map(|p| (p.source_path(&r), r.clone())))
        .filter(|(media, _)| media.is_file())
        .and_then(|(media, r)| {
            let dur = p
                .as_ref()
                .and_then(|p| p.timeline().source(&r.id))
                .map(|s| s.duration.to_units(1000))
                .unwrap_or(1_000);
            grab_frame(&tools, &media, dur, &frame_path).then_some(media)
        });
    let mut cmd = FfmpegCommand::new();
    cmd.texts(["-v", "error", "-y"]);
    if bg.is_some() {
        cmd.texts(["-loop", "1", "-framerate", "30"])
            .input(&frame_path);
    } else {
        cmd.texts([
            "-f",
            "lavfi",
            "-i",
            &format!(
                "color=c=0x242424:s={w}x{h}:r=30:d={:.3}",
                span_end.max(1_000) as f64 / 1000.0
            ),
        ]);
    }
    let fit = if bg.is_some() {
        format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},")
    } else {
        String::new()
    };
    let chain = if filters.is_empty() {
        "null".to_string()
    } else {
        filters.join(",")
    };
    let vf = format!("{fit}{chain},select='eq(n,{preview_frame})'");
    cmd.texts(["-vf", &vf, "-frames:v", "1"]).path(&out_path);
    let ran = capture_ffmpeg(&tools.ffmpeg, &cmd, FFMPEG_TIMEOUT)?;
    if !ran.status.success() || !out_path.is_file() {
        return Err(bad(format!(
            "ffmpeg did not produce the caption preview: {}",
            ran.stderr.trim()
        )));
    }
    let modified = std::fs::metadata(&out_path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64);
    Ok(json!({
        "status": "ok",
        "path": out_path.display().to_string(),
        "style": style.id,
        "preset": preset.name(),
        "width": w,
        "height": h,
        "mtime_ms": modified,
    }))
}

#[cfg(test)]
mod tests {
    use super::Scratch;

    #[test]
    fn two_previews_get_two_folders_and_each_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (Scratch::new(dir.path()), Scratch::new(dir.path()));
        assert_ne!(a.0, b.0);
        std::fs::create_dir_all(&a.0).unwrap();
        let made = a.0.clone();
        drop(a);
        assert!(!made.exists());
    }
}
