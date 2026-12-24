//! Looking at the takes of a keep list (`START END [label]` per line) before cutting.
//!
//! `motion.score {dir, source, beats}` or `{dir, source, start_s, end_s}`: camera movement from
//! the picture alone. Motion is the mean absolute difference between consecutive 160x90 grey
//! frames at 6 fps. A mean under 6 is a calm talking head; a spike over 15 is a camera move or
//! reframe. With `beats` each span gets a verdict; with `start_s`/`end_s` every frame pair of the
//! span is listed, to find a calm window inside it.
//!
//! `motion.storyboard {dir, source, beats, dry_run?}`: one labelled frame per span, a third of the
//! way in (usually inside speech, not the trailing pause), and a three-column contact sheet of
//! them, under `analysis/storyboard/`.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use rightkit_engine_host::env::Env;
use rightkit_ffmpeg::FfmpegCommand;
use rightkit_timeline::title::escape_filter_path;
use rightkit_video_project::engine::{bad, find_source, io_err, media_tools, title_font};
use rightkit_video_project::keeplist::{read_keeplist, KeepSpan};
use rightkit_video_project::worker::{
    run_ffmpeg, spawn_ffmpeg, RunOptions, StdioMode, StdioPolicy,
};
use rightkit_video_project::{Access, MediaTools, Project, ProjectError};
use serde::Deserialize;
use serde_json::{json, Value};

pub const METHODS: &[&str] = &["motion.score", "motion.storyboard"];

const SAMPLE_FPS: u32 = 6;
const FRAME_WIDTH: usize = 160;
const FRAME_HEIGHT: usize = 90;
/// A frame pair above this is a camera move.
const SPIKE: f64 = 15.0;
/// This many spikes in a span, or a maximum above [`DROP_MAX`], and it is dropped or trimmed.
const DROP_SPIKES: usize = 2;
const DROP_MAX: f64 = 20.0;
/// A maximum above this is worth a look.
const WATCH_MAX: f64 = 14.0;

/// Width of a storyboard frame, px.
const BOARD_WIDTH: u32 = 360;
const SHEET_COLUMNS: usize = 3;

pub fn handle_method(
    method: &str,
    params: &Value,
    env: &Env,
    dry_run: bool,
) -> Option<Result<Value, ProjectError>> {
    match method {
        "motion.score" => Some(score(params, env)),
        "motion.storyboard" => Some(storyboard(params, env, dry_run)),
        _ => None,
    }
}

#[derive(Deserialize)]
struct Params {
    dir: String,
    source: String,
    beats: Option<String>,
    start_s: Option<f64>,
    end_s: Option<f64>,
}

fn parse(params: &Value) -> Result<Params, ProjectError> {
    serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))
}

/// The project and the media file of the named source.
fn open(q: &Params) -> Result<(Project, PathBuf), ProjectError> {
    let p = Project::open(Path::new(&q.dir), Access::Read)?;
    let record = find_source(&p, &q.source)?.clone();
    let media = p.source_path(&record);
    if !media.is_file() {
        return Err(bad(format!("media is missing: {}", media.display())));
    }
    Ok((p, media))
}

/// Mean absolute difference of each consecutive pair of grey frames of `frame` bytes.
fn differences(pixels: &[u8], frame: usize) -> Vec<f64> {
    let frames: Vec<&[u8]> = pixels.chunks_exact(frame).collect();
    frames
        .windows(2)
        .map(|pair| {
            let sum: u64 = pair[0]
                .iter()
                .zip(pair[1])
                .map(|(a, b)| u64::from(a.abs_diff(*b)))
                .sum();
            sum as f64 / frame as f64
        })
        .collect()
}

#[derive(Debug, PartialEq)]
struct SpanScore {
    mean: f64,
    max: f64,
    spikes: usize,
    verdict: &'static str,
}

/// `None` for a span too short to hold two frames.
fn judge(motion: &[f64]) -> Option<SpanScore> {
    if motion.is_empty() {
        return None;
    }
    let mean = motion.iter().sum::<f64>() / motion.len() as f64;
    let max = motion.iter().copied().fold(0.0, f64::max);
    let spikes = motion.iter().filter(|m| **m > SPIKE).count();
    let verdict = if spikes >= DROP_SPIKES || max > DROP_MAX {
        "drop_or_trim"
    } else if max > WATCH_MAX {
        "watch"
    } else {
        "calm"
    };
    Some(SpanScore {
        mean,
        max,
        spikes,
        verdict,
    })
}

fn motion_of(
    tools: &MediaTools,
    media: &Path,
    start_s: f64,
    duration_s: f64,
) -> Result<Vec<f64>, ProjectError> {
    let vf = format!("fps={SAMPLE_FPS},scale={FRAME_WIDTH}:{FRAME_HEIGHT},format=gray");
    let mut cmd = FfmpegCommand::default();
    let (start, duration) = (start_s.to_string(), duration_s.to_string());
    for arg in [
        "-hide_banner",
        "-nostdin",
        "-loglevel",
        "error",
        "-ss",
        start.as_str(),
        "-t",
        duration.as_str(),
        "-i",
    ] {
        cmd.text(arg);
    }
    cmd.path(media);
    for arg in [
        "-vf",
        vf.as_str(),
        "-f",
        "rawvideo",
        "-pix_fmt",
        "gray",
        "-",
    ] {
        cmd.text(arg);
    }
    let mut child = spawn_ffmpeg(
        &tools.ffmpeg,
        &cmd,
        StdioPolicy {
            stdin: StdioMode::Null,
            stdout: StdioMode::Piped,
            stderr: StdioMode::Null,
        },
    )
    .map_err(io_err(format!("running {}", tools.ffmpeg.display())))?;
    let mut pixels = Vec::new();
    child
        .take_stdout()
        .ok_or_else(|| bad("ffmpeg gave no output pipe"))?
        .read_to_end(&mut pixels)
        .map_err(io_err("reading ffmpeg frames".into()))?;
    let status = child.wait().map_err(io_err("waiting for ffmpeg".into()))?;
    if !status.success() {
        return Err(ProjectError::RenderFailed {
            message: format!("ffmpeg frame pass exited with {status}"),
        });
    }
    Ok(differences(&pixels, FRAME_WIDTH * FRAME_HEIGHT))
}

fn score(params: &Value, env: &Env) -> Result<Value, ProjectError> {
    let q = parse(params)?;
    let tools = media_tools(env)?;
    let (_p, media) = open(&q)?;
    match (&q.beats, q.start_s, q.end_s) {
        (Some(beats), None, None) => {
            let mut rows = Vec::new();
            for span in read_keeplist(Path::new(beats))? {
                let motion = motion_of(&tools, &media, span.start_s, span.end_s - span.start_s)?;
                let Some(s) = judge(&motion) else { continue };
                rows.push(json!({
                    "label": span.label,
                    "start_s": span.start_s,
                    "end_s": span.end_s,
                    "mean_motion": s.mean,
                    "max_motion": s.max,
                    "spikes": s.spikes,
                    "verdict": s.verdict,
                }));
            }
            Ok(json!({ "status": "ok", "beats": rows }))
        }
        (None, Some(start_s), Some(end_s)) if end_s > start_s => {
            let motion = motion_of(&tools, &media, start_s, end_s - start_s)?;
            let s = judge(&motion).ok_or_else(|| bad("the span holds fewer than two frames"))?;
            let samples: Vec<Value> = motion
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    json!({
                        "t_s": start_s + i as f64 / f64::from(SAMPLE_FPS),
                        "motion": m,
                        "camera_move": *m > SPIKE,
                    })
                })
                .collect();
            Ok(json!({
                "status": "ok",
                "start_s": start_s,
                "end_s": end_s,
                "mean_motion": s.mean,
                "max_motion": s.max,
                "samples": samples,
            }))
        }
        _ => Err(bad(
            "pass beats, or start_s and end_s with end_s after start_s",
        )),
    }
}

/// A third of the way into a span, in hundredths of a second rounded down.
fn board_time(span: &KeepSpan) -> f64 {
    let length_ms = ((span.end_s - span.start_s) * 1000.0).round() as i64;
    span.start_s + (length_ms / 30) as f64 / 100.0
}

/// A span's label as part of a file name.
fn file_label(label: &str) -> String {
    label
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn ffmpeg(tools: &MediaTools, cmd: &FfmpegCommand) -> Result<(), ProjectError> {
    run_ffmpeg(
        &tools.ffmpeg,
        cmd,
        RunOptions {
            timeout: Duration::from_secs(120),
            cancel: Arc::new(AtomicBool::new(false)),
            on_progress: &mut |_| {},
        },
    )?;
    Ok(())
}

fn storyboard(params: &Value, env: &Env, dry_run: bool) -> Result<Value, ProjectError> {
    let q = parse(params)?;
    let beats = q
        .beats
        .as_deref()
        .ok_or_else(|| bad("missing param: beats"))?;
    let spans = read_keeplist(Path::new(beats))?;
    if spans.is_empty() {
        return Err(bad("the keep list has no spans"));
    }
    let (p, media) = open(&q)?;
    let out = p.dir.join("analysis").join("storyboard");
    let board = out.join("board");
    let sheet = out.join("sheet.png");
    let rows = spans.len().div_ceil(SHEET_COLUMNS);
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {
                "command": "motion.storyboard",
                "board": board.display().to_string(),
                "sheet": sheet.display().to_string(),
                "frames": spans.len(),
            },
        }));
    }
    let tools = media_tools(env)?;
    let font = title_font(env).ok_or_else(|| bad("frame labels need the bundled title font"))?;
    let font = escape_filter_path(&font).map_err(|e| bad(e.to_string()))?;
    std::fs::create_dir_all(&board).map_err(io_err(format!("creating {}", board.display())))?;
    for entry in std::fs::read_dir(&board)
        .map_err(io_err(format!("reading {}", board.display())))?
        .flatten()
    {
        if entry.path().extension().is_some_and(|e| e == "jpg") {
            std::fs::remove_file(entry.path())
                .map_err(io_err(format!("removing {}", entry.path().display())))?;
        }
    }

    let mut frames = Vec::new();
    let mut list = String::new();
    let label_file = out.join(".label.txt");
    for (i, span) in spans.iter().enumerate() {
        std::fs::write(&label_file, format!("{} {}s", span.label, span.start_s))
            .map_err(io_err(format!("writing {}", label_file.display())))?;
        let text = escape_filter_path(&label_file).map_err(|e| bad(e.to_string()))?;
        let vf = format!(
            "scale={BOARD_WIDTH}:-1,drawtext=fontfile={font}:textfile={text}:expansion=none:fontsize=20:fontcolor=yellow:x=8:y=8:box=1:boxcolor=black@0.6"
        );
        let at_s = board_time(span);
        let at = at_s.to_string();
        let image = board.join(format!("{i:02}_{}.jpg", file_label(&span.label)));
        let mut cmd = FfmpegCommand::default();
        for arg in [
            "-hide_banner",
            "-nostdin",
            "-y",
            "-loglevel",
            "error",
            "-ss",
            at.as_str(),
            "-i",
        ] {
            cmd.text(arg);
        }
        cmd.path(&media);
        for arg in ["-frames:v", "1", "-vf", vf.as_str()] {
            cmd.text(arg);
        }
        cmd.path(&image);
        ffmpeg(&tools, &cmd)?;
        if !image.is_file() {
            return Err(bad(format!("no frame at {at_s} s of the source")));
        }
        list.push_str(&format!(
            "file '{}'\n",
            image.display().to_string().replace('\'', "'\\''")
        ));
        frames.push(json!({
            "label": span.label,
            "start_s": span.start_s,
            "at_s": at_s,
            "image": image.display().to_string(),
        }));
    }
    let _ = std::fs::remove_file(&label_file);

    let list_file = out.join(".frames.txt");
    std::fs::write(&list_file, list).map_err(io_err(format!("writing {}", list_file.display())))?;
    let tile = format!("tile={SHEET_COLUMNS}x{rows}:margin=6:padding=6");
    let mut cmd = FfmpegCommand::default();
    for arg in [
        "-hide_banner",
        "-nostdin",
        "-y",
        "-loglevel",
        "error",
        "-f",
        "concat",
        "-safe",
        "0",
        "-i",
    ] {
        cmd.text(arg);
    }
    cmd.path(&list_file);
    for arg in ["-vf", tile.as_str(), "-frames:v", "1"] {
        cmd.text(arg);
    }
    cmd.path(&sheet);
    let tiled = ffmpeg(&tools, &cmd);
    let _ = std::fs::remove_file(&list_file);
    tiled?;

    Ok(json!({
        "status": "ok",
        "sheet": sheet.display().to_string(),
        "frames": frames,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_differences_are_mean_absolute_pixel_differences() {
        let pixels = [0, 0, 10, 30, 10, 30];
        assert_eq!(differences(&pixels, 2), vec![20.0, 0.0]);
    }

    #[test]
    fn verdicts_follow_the_spike_and_maximum_thresholds() {
        let verdict = |m: &[f64]| judge(m).unwrap().verdict;
        assert_eq!(verdict(&[3.0, 14.0]), "calm");
        assert_eq!(verdict(&[3.0, 14.1]), "watch");
        assert_eq!(verdict(&[16.0, 3.0]), "watch");
        assert_eq!(verdict(&[16.0, 16.0]), "drop_or_trim");
        assert_eq!(verdict(&[20.1]), "drop_or_trim");
        assert!(judge(&[]).is_none());
    }

    #[test]
    fn the_board_frame_is_a_third_in_to_the_hundredth() {
        let span = |start_s, end_s| KeepSpan {
            start_s,
            end_s,
            label: String::new(),
        };
        assert!((board_time(&span(10.0, 10.9)) - 10.3).abs() < 1e-9);
        assert!((board_time(&span(1.0, 3.0)) - 1.66).abs() < 1e-9);
    }
}
