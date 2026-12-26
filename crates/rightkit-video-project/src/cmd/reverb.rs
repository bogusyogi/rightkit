//! `audio.reverb_throw {input, output, throw_s?, reverb?, tail_pad_s?, wet?, dry_run?}`: the
//! clip plays dry, and only its last `throw_s` seconds bloom into a reverb tail that rings out
//! into silence. The output is normalized to -3 dB.
//!
//! The reverb is SoX Freeverb (`sox` on PATH; it is not bundled), because FFmpeg's `afir`
//! convolution writes silence in common builds. Everything else runs on the bundled FFmpeg.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use rightkit_engine_host::env::Env;
use rightkit_ffmpeg::FfmpegCommand;
use rightkit_fs::atomic::{AtomicWriteOptions, ReplaceMode};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::engine::{bad, io_err, media_tools};
use crate::fsutil::owned_ffmpeg_output;
use crate::worker::{capture_ffmpeg, run_ffmpeg, RunOptions};
use crate::{MediaTools, ProjectError};

pub const METHODS: &[&str] = &["audio.reverb_throw"];

/// How much of the ending goes to the reverb, in seconds: the last beat or chord.
const THROW_S: f64 = 0.7;
/// SoX reverberance, 0 to 100 (78 is a hall of about 2 to 3 s).
const REVERB: f64 = 78.0;
/// Silence appended so the tail has room to ring, in seconds.
const TAIL_PAD_S: f64 = 4.0;
/// Level of the wet tail against the dry body.
const WET: f64 = 1.0;
/// Peak of the output, dB.
const PEAK_DB: f64 = -3.0;

const STEP_TIMEOUT: Duration = Duration::from_secs(300);
const TEMP_OWNER: &str = "rightkit-video-project:reverb";

#[derive(Deserialize)]
struct Params {
    input: PathBuf,
    output: PathBuf,
    throw_s: Option<f64>,
    reverb: Option<f64>,
    tail_pad_s: Option<f64>,
    wet: Option<f64>,
}

#[derive(Debug, Clone, Copy)]
struct Throw {
    throw_s: f64,
    reverb: f64,
    tail_pad_s: f64,
    wet: f64,
}

impl Throw {
    fn from(q: &Params) -> Result<Self, ProjectError> {
        let t = Throw {
            throw_s: q.throw_s.unwrap_or(THROW_S),
            reverb: q.reverb.unwrap_or(REVERB),
            tail_pad_s: q.tail_pad_s.unwrap_or(TAIL_PAD_S),
            wet: q.wet.unwrap_or(WET),
        };
        if !(t.throw_s.is_finite() && t.throw_s > 0.0) {
            return Err(bad("throw_s must be greater than 0"));
        }
        if !(0.0..=100.0).contains(&t.reverb) {
            return Err(bad("reverb must be 0..=100"));
        }
        if !(t.tail_pad_s.is_finite() && t.tail_pad_s >= 0.0) {
            return Err(bad("tail_pad_s must be 0 or more"));
        }
        if !(t.wet.is_finite() && t.wet >= 0.0) {
            return Err(bad("wet must be 0 or more"));
        }
        Ok(t)
    }
}

pub fn handle_method(
    method: &str,
    params: &Value,
    env: &Env,
    dry_run: bool,
) -> Option<Result<Value, ProjectError>> {
    if method != "audio.reverb_throw" {
        return None;
    }
    Some(reverb_throw(params, env, dry_run))
}

/// Where the thrown part starts, in seconds and in the whole milliseconds `adelay` takes.
fn throw_start(duration_s: f64, throw_s: f64) -> Result<(f64, i64), ProjectError> {
    let start = duration_s - throw_s;
    if start < 0.0 {
        return Err(bad(format!(
            "throw_s {throw_s} is longer than the clip ({duration_s:.3} s)"
        )));
    }
    Ok((start, (start * 1000.0).round_ties_even() as i64))
}

/// Puts the finished file at `output` whole, and never over a file that appeared meanwhile.
fn publish(made: &Path, output: &Path) -> Result<(), ProjectError> {
    let temp = owned_ffmpeg_output(output, TEMP_OWNER)?;
    std::fs::copy(made, temp.path())
        .map_err(io_err(format!("writing beside {}", output.display())))?;
    let new_only = AtomicWriteOptions {
        replace: ReplaceMode::NoReplace,
        ..AtomicWriteOptions::default()
    };
    temp.publish(new_only)
        .map_err(|e| ProjectError::io(format!("publishing {}", output.display()), e.into()))
}

/// `max_volume` in dB from a `volumedetect` report.
fn parse_max_volume(report: &str) -> Option<f64> {
    report
        .lines()
        .find_map(|line| line.split_once("max_volume:"))
        .and_then(|(_, value)| value.split_whitespace().next())
        .and_then(|value| value.parse().ok())
}

fn reverb_throw(params: &Value, env: &Env, dry_run: bool) -> Result<Value, ProjectError> {
    let q: Params =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let throw = Throw::from(&q)?;
    if !q.input.is_file() {
        return Err(bad(format!("no input file {}", q.input.display())));
    }
    // Only a new file is written: an existing one may be the input under another spelling, or
    // something this command did not make.
    if q.output.symlink_metadata().is_ok() {
        return Err(bad(format!(
            "output already exists: {}",
            q.output.display()
        )));
    }
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {
                "command": "audio.reverb_throw",
                "input": q.input.display().to_string(),
                "output": q.output.display().to_string(),
                "throw_s": throw.throw_s,
                "reverb": throw.reverb,
                "tail_pad_s": throw.tail_pad_s,
                "wet": throw.wet,
            },
        }));
    }
    let tools = media_tools(env)?;
    let probe = crate::probe::probe_file(&tools, &q.input)?;
    let duration_s = probe.duration.0 as f64 / rightkit_timeline::TICKS_PER_SECOND as f64;
    let (start_s, delay_ms) = throw_start(duration_s, throw.throw_s)?;

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let work = std::env::temp_dir().join(format!("reverb-throw-{}-{stamp}", std::process::id()));
    std::fs::create_dir(&work).map_err(io_err(format!("creating {}", work.display())))?;
    let made = render(&tools, &q, throw, &work, start_s, delay_ms);
    let _ = std::fs::remove_dir_all(&work);
    let gain_db = made?;

    Ok(json!({
        "status": "ok",
        "output": q.output.display().to_string(),
        "throw_s": throw.throw_s,
        "reverb": throw.reverb,
        "tail_pad_s": throw.tail_pad_s,
        "wet": throw.wet,
        "gain_db": gain_db,
    }))
}

fn step(
    tools: &MediaTools,
    before: &[&str],
    input: &Path,
    after: &[&str],
    output: &Path,
) -> Result<(), ProjectError> {
    let mut cmd = FfmpegCommand::default();
    for arg in ["-hide_banner", "-nostdin", "-y", "-loglevel", "error"] {
        cmd.text(arg);
    }
    for arg in before {
        cmd.text(*arg);
    }
    cmd.text("-i");
    cmd.path(input);
    for arg in after {
        cmd.text(*arg);
    }
    cmd.path(output);
    run_ffmpeg(
        &tools.ffmpeg,
        &cmd,
        RunOptions {
            timeout: STEP_TIMEOUT,
            cancel: Arc::new(AtomicBool::new(false)),
            on_progress: &mut |_| {},
        },
    )?;
    Ok(())
}

/// Writes `q.output` through the work folder and returns the gain applied, in dB.
fn render(
    tools: &MediaTools,
    q: &Params,
    throw: Throw,
    work: &Path,
    start_s: f64,
    delay_ms: i64,
) -> Result<f64, ProjectError> {
    let tail_source = work.join("tailsrc.wav");
    let tail_padded = work.join("tailpad.wav");
    let wet = work.join("wet.wav");
    let dry = work.join("dry.wav");
    let raw = work.join("raw.wav");
    let pad = format!("apad=pad_dur={}", throw.tail_pad_s);

    // 1. The ending alone, padded so the reverb can ring out.
    let (start, length) = (start_s.to_string(), throw.throw_s.to_string());
    step(
        tools,
        &["-ss", &start, "-t", &length],
        &q.input,
        &[],
        &tail_source,
    )?;
    step(tools, &[], &tail_source, &["-af", &pad], &tail_padded)?;
    // 2. Wet-only Freeverb on that ending.
    freeverb(&tail_padded, &wet, throw.reverb)?;
    // 3. The dry clip, padded to match.
    step(tools, &[], &q.input, &["-af", &pad], &dry)?;
    // 4. The wet tail comes in at the cut, under the dry body.
    mix(tools, &dry, &wet, delay_ms, throw.wet, &raw)?;
    // 5. Normalize the peak.
    let gain = PEAK_DB - max_volume(tools, &raw)?;
    let volume = format!("volume={gain:.2}dB");
    let normal = work
        .join("out")
        .with_extension(q.output.extension().unwrap_or_default());
    step(tools, &[], &raw, &["-af", &volume], &normal)?;
    publish(&normal, &q.output)?;
    Ok((gain * 100.0).round() / 100.0)
}

fn freeverb(input: &Path, output: &Path, reverb: f64) -> Result<(), ProjectError> {
    let mut args: Vec<OsString> = vec![input.into(), output.into()];
    // Wet only, then reverberance, HF damping, room scale, stereo depth, pre-delay, wet gain.
    for arg in [
        "reverb",
        "-w",
        &reverb.to_string(),
        "45",
        "100",
        "100",
        "20",
        "1",
    ] {
        args.push(arg.into());
    }
    let ran = rightkit_child_process::run(
        "sox",
        args,
        &rightkit_child_process::RunOptions::new(STEP_TIMEOUT),
    )
    .map_err(|e| {
        ProjectError::MediaToolMissing(format!(
            "the reverb throw needs SoX: cannot run `sox` from PATH: {e}"
        ))
    })?;
    if ran.timed_out || !ran.status.success() {
        return Err(ProjectError::RenderFailed {
            message: format!(
                "sox exited with {}: {}",
                ran.status,
                String::from_utf8_lossy(&ran.stderr.bytes).trim()
            ),
        });
    }
    Ok(())
}

fn mix(
    tools: &MediaTools,
    dry: &Path,
    wet: &Path,
    delay_ms: i64,
    level: f64,
    output: &Path,
) -> Result<(), ProjectError> {
    let graph = format!(
        "[1:a]adelay={delay_ms}|{delay_ms}[wd];[0:a][wd]amix=inputs=2:weights=1 {level}:normalize=0[mix]"
    );
    let mut cmd = FfmpegCommand::default();
    for arg in ["-hide_banner", "-nostdin", "-y", "-loglevel", "error", "-i"] {
        cmd.text(arg);
    }
    cmd.path(dry);
    cmd.text("-i");
    cmd.path(wet);
    for arg in ["-filter_complex", graph.as_str(), "-map", "[mix]"] {
        cmd.text(arg);
    }
    cmd.path(output);
    run_ffmpeg(
        &tools.ffmpeg,
        &cmd,
        RunOptions {
            timeout: STEP_TIMEOUT,
            cancel: Arc::new(AtomicBool::new(false)),
            on_progress: &mut |_| {},
        },
    )?;
    Ok(())
}

fn max_volume(tools: &MediaTools, file: &Path) -> Result<f64, ProjectError> {
    let mut cmd = FfmpegCommand::default();
    for arg in ["-hide_banner", "-nostdin", "-nostats", "-i"] {
        cmd.text(arg);
    }
    cmd.path(file);
    for arg in ["-af", "volumedetect", "-f", "null", "-"] {
        cmd.text(arg);
    }
    let ran = capture_ffmpeg(&tools.ffmpeg, &cmd, STEP_TIMEOUT)?;
    parse_max_volume(&ran.stderr).ok_or_else(|| ProjectError::RenderFailed {
        message: format!("ffmpeg reported no peak level for {}", file.display()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_reverb_throw_the_skill_ships() {
        let q: Params =
            serde_json::from_value(json!({"input": "a.wav", "output": "b.wav"})).unwrap();
        let t = Throw::from(&q).unwrap();
        assert_eq!(
            (t.throw_s, t.reverb, t.tail_pad_s, t.wet),
            (0.7, 78.0, 4.0, 1.0)
        );
    }

    #[test]
    fn an_existing_output_is_refused_however_it_is_spelled() {
        let d = tempfile::tempdir().unwrap();
        let input = d.path().join("a.wav");
        std::fs::write(&input, b"x").unwrap();
        let suite = rightkit_roots::Suite::per_run_temp("video-project-reverb").unwrap();
        let env = Env::new("windows", None, suite.app_root("app").unwrap(), None);
        let run =
            |output: PathBuf| reverb_throw(&json!({"input": input, "output": output}), &env, true);
        assert!(run(input.clone()).is_err());
        std::fs::create_dir(d.path().join("sub")).unwrap();
        assert!(run(d.path().join("sub").join("..").join("a.wav")).is_err());
        let link = d.path().join("link.wav");
        std::fs::hard_link(&input, &link).unwrap();
        assert!(run(link).is_err());
        // The same file only where the filesystem folds case.
        let upper = d.path().join("A.WAV");
        if upper.exists() {
            assert!(run(upper).is_err());
        }
        // Another file that is already there is not written over either.
        let other = d.path().join("other.wav");
        std::fs::write(&other, b"y").unwrap();
        assert!(run(other).is_err());
        assert!(run(d.path().join("b.wav")).is_ok());
    }

    #[test]
    fn the_tail_starts_one_throw_before_the_end() {
        assert_eq!(throw_start(5.0, 0.7).unwrap().1, 4300);
        assert!(throw_start(0.5, 0.7).is_err());
    }

    #[test]
    fn the_peak_is_read_from_the_volumedetect_report() {
        let report = "[Parsed_volumedetect_0 @ 0x1] mean_volume: -20.1 dB\n[Parsed_volumedetect_0 @ 0x1] max_volume: -7.4 dB\n";
        assert_eq!(parse_max_volume(report), Some(-7.4));
        assert_eq!(parse_max_volume("nothing"), None);
    }
}
