//! Approval-gated 9:16 render: ffmpeg `crop` driven by per-frame `sendcmd` positions
//! interpolated from the plan's keyframes, then scaled to the delivery size.

use crate::error::{ReframeError, Result};
use crate::media::{blake3_file, probe, run_error, Tools};
use crate::plan::{PlanMode, ReframePlan};
use rightkit_ffmpeg::runner::run_capture_with;
use rightkit_ffmpeg::{CancellationToken, FfmpegCommand, RunOptions};
use rightkit_fs::{atomic_write, publish_file, sweep_owned_temps, OwnedTemp};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const RECEIPT_SCHEMA: &str = "cutright.reframe.render-receipt.v1";
/// Label of this crate's temps, so that the sweep never takes another writer's.
const TEMP_OWNER: &str = "rightkit-reframe:render";

#[derive(Debug, Clone)]
pub struct RenderOptions {
    /// Output frame rate for the interpolated path (default: the source's).
    pub fps: Option<f64>,
    pub video_args: Vec<String>,
    pub audio_args: Vec<String>,
    /// Re-hash the source and refuse if it changed since analysis (locked invariant).
    pub verify_source: bool,
}

/// A high-quality H.264 encoder the platform's ffmpeg usually lists, with no check that it
/// does. The engine replaces these with the encoder its selection point resolves.
fn host_video_args() -> &'static [&'static str] {
    host_video_args_for(std::env::consts::OS)
}

fn host_video_args_for(os: &str) -> &'static [&'static str] {
    match os {
        "macos" => &[
            "-c:v",
            "h264_videotoolbox",
            "-profile:v",
            "high",
            "-q:v",
            "80",
        ],
        "windows" => &[
            "-c:v",
            "h264_mf",
            "-rate_control",
            "quality",
            "-quality",
            "95",
        ],
        _ => &["-c:v", "libx264", "-preset", "slow", "-crf", "18"],
    }
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            fps: None,
            video_args: host_video_args().iter().map(|a| a.to_string()).collect(),
            audio_args: ["-c:a", "copy"].map(String::from).to_vec(),
            verify_source: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderReceipt {
    pub schema: String,
    pub plan_hash: String,
    pub source_blake3: String,
    pub approver: String,
    pub approved_at: String,
    pub mode: PlanMode,
    pub output: String,
    pub output_blake3: String,
    pub output_width: u32,
    pub output_height: u32,
    pub fps: f64,
    pub crop_commands: usize,
    /// True when an identical earlier render was found and reused (idempotent retry).
    #[serde(default)]
    pub reused: bool,
}

/// Crop positions at output-frame times: `(t_seconds, x, y)`, emitted only when the integer
/// position changes. Linear between keyframes, held across a cut.
pub fn crop_commands(plan: &ReframePlan, fps: f64) -> Vec<(f64, u32, u32)> {
    let ks = &plan.keyframes;
    let mut out = Vec::new();
    if ks.is_empty() {
        return out;
    }
    let frames = ((plan.duration_ms as f64 / 1000.0) * fps).ceil() as u64;
    let mut last: Option<(u32, u32)> = None;
    let mut seg = 0usize;
    for i in 0..frames {
        let t_ms = i as f64 * 1000.0 / fps;
        while seg + 1 < ks.len() && (ks[seg + 1].t_ms as f64) <= t_ms {
            seg += 1;
        }
        let a = &ks[seg];
        let (x, y) = match ks.get(seg + 1) {
            Some(b) if t_ms > a.t_ms as f64 && !b.shot_boundary => {
                let f = ((t_ms - a.t_ms as f64) / (b.t_ms - a.t_ms).max(1) as f64).clamp(0.0, 1.0);
                (
                    a.x as f64 + (b.x as f64 - a.x as f64) * f,
                    a.y as f64 + (b.y as f64 - a.y as f64) * f,
                )
            }
            _ => (a.x as f64, a.y as f64),
        };
        let max_x = (plan.source_width - plan.crop_width) as f64;
        let max_y = (plan.source_height - plan.crop_height) as f64;
        let ev = |v: f64, max: f64| ((((v.clamp(0.0, max)) / 2.0).round() as i64) * 2) as u32;
        let pos = (
            ev(x, max_x).min(max_x as u32),
            ev(y, max_y).min(max_y as u32),
        );
        if last != Some(pos) {
            out.push((t_ms / 1000.0, pos.0, pos.1));
            last = Some(pos);
        }
    }
    out
}

pub fn command_file_text(cmds: &[(f64, u32, u32)]) -> String {
    let mut s = String::new();
    for (t, x, y) in cmds {
        s.push_str(&format!("{t:.4} crop@rf x {x}, crop@rf y {y};\n"));
    }
    s
}

/// The `sendcmd` file name. It is written into the filter graph unescaped, so every
/// character of the output stem that could end or extend a filter is replaced.
fn command_file_name(stem: &str) -> String {
    let safe: String = stem
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{safe}.reframe.cmd")
}

/// The video filter chain (`sendcmd` only when the path actually moves).
pub fn filter_chain(plan: &ReframePlan, cmd_file_name: Option<&str>, x0: u32, y0: u32) -> String {
    let mut chain = Vec::new();
    if let Some(name) = cmd_file_name {
        chain.push(format!("sendcmd=f={name}"));
    }
    chain.push(format!(
        "crop@rf=w={}:h={}:x={x0}:y={y0}",
        plan.crop_width, plan.crop_height
    ));
    chain.push(format!(
        "scale={}:{}:flags=bicubic",
        plan.output_width, plan.output_height
    ));
    chain.push("setsar=1".into());
    chain.push("format=yuv420p".into());
    chain.join(",")
}

fn receipt_path(out: &Path) -> PathBuf {
    let mut p = out.as_os_str().to_owned();
    p.push(".reframe-receipt.json");
    PathBuf::from(p)
}

/// Render the 9:16 delivery. Refuses unless the plan is approved (plan + every anchor, hash
/// intact) and the source is still the media that was analysed. Idempotent: an identical
/// existing output (same plan hash, source and output bytes) is reused.
pub fn render(
    tools: &Tools,
    source: &Path,
    plan: &ReframePlan,
    out: &Path,
    opts: &RenderOptions,
) -> Result<RenderReceipt> {
    plan.require_approved()?;
    let approval = plan.approval.as_ref().expect("checked by require_approved");
    let plan_hash = plan.plan_hash();
    if opts.verify_source {
        let found = blake3_file(source)?;
        if found != plan.source_blake3 {
            return Err(ReframeError::SourceChanged {
                expected: plan.source_blake3.clone(),
                found,
            });
        }
    }
    let info = probe(tools, source)?;
    if (info.width, info.height) != (plan.source_width, plan.source_height) {
        return Err(ReframeError::Invalid(format!(
            "source is {}x{} but the plan was made for {}x{}",
            info.width, info.height, plan.source_width, plan.source_height
        )));
    }
    let fps = opts.fps.unwrap_or(info.fps).clamp(1.0, 240.0);

    // Idempotent retry.
    let rpath = receipt_path(out);
    if out.is_file() {
        if let Ok(text) = std::fs::read_to_string(&rpath) {
            if let Ok(mut prev) = serde_json::from_str::<RenderReceipt>(&text) {
                if prev.plan_hash == plan_hash
                    && prev.source_blake3 == plan.source_blake3
                    && (prev.fps - fps).abs() < 1e-9
                    && blake3_file(out)? == prev.output_blake3
                {
                    prev.reused = true;
                    return Ok(prev);
                }
            }
        }
    }

    let dir = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&dir)?;
    sweep_owned_temps(&dir, TEMP_OWNER).map_err(std::io::Error::from)?;
    let stem = out
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("reframe");
    let ext = out
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("mp4")
        .to_ascii_lowercase();
    let muxer = match ext.as_str() {
        "mkv" => "matroska",
        "m4v" => "mp4",
        ext => ext,
    };
    if out.file_name().is_none() {
        return Err(ReframeError::Invalid("output needs a file name".into()));
    }
    if same_existing_file(source, out) {
        return Err(ReframeError::Invalid("output is the source".into()));
    }
    if plan.keyframes.is_empty() {
        return Err(ReframeError::Invalid("plan has no keyframes".into()));
    }
    // Dropping it removes what was not published.
    let temp = OwnedTemp::create(out, TEMP_OWNER).map_err(std::io::Error::from)?;
    let part = temp.path().to_path_buf();
    let cmd_name = command_file_name(stem);
    let cmd_path = dir.join(&cmd_name);

    let cmds = crop_commands(plan, fps);
    let (x0, y0) = cmds
        .first()
        .map(|c| (c.1, c.2))
        .unwrap_or_else(|| (plan.keyframes[0].x, plan.keyframes[0].y));
    let moving = cmds.len() > 1;
    if moving {
        atomic_write(&cmd_path, command_file_text(&cmds).as_bytes())
            .map_err(std::io::Error::from)?;
    }
    let filter = filter_chain(plan, moving.then_some(cmd_name.as_str()), x0, y0);

    let mut cmd = FfmpegCommand::new();
    cmd.texts(["-v", "error", "-nostdin", "-y", "-i"])
        .path(source)
        .texts(["-map", "0:v:0", "-map", "0:a?", "-vf"])
        .text(filter)
        .texts(opts.video_args.iter().cloned())
        .texts(opts.audio_args.iter().cloned())
        .texts(["-movflags", "+faststart", "-f", muxer])
        .path(&part);
    // The child runs in `dir`, which keeps the sendcmd path relative: no drive-letter escaping
    // on Windows. Stdin is null and both streams are captured, as with `Command::output`.
    let run = RunOptions::unbounded(CancellationToken::new())
        .with_kill_grace(Duration::ZERO)
        .with_current_dir(&dir);
    let result = rightkit_ffmpeg::verify_ffmpeg_handle(
        &tools.ffmpeg,
        rightkit_ffmpeg::EXPORT_ASS_ZIMG_VARIANT,
        Duration::from_secs(30),
    )
    .or_else(|_| {
        rightkit_ffmpeg::verify_ffmpeg_handle(
            &tools.ffmpeg,
            rightkit_ffmpeg::EXPORT_ASS_VARIANT,
            Duration::from_secs(30),
        )
    })
    .map_err(|e| ReframeError::Ffmpeg(e.to_string()))
    .and_then(|binary| run_capture_with(&binary, &cmd, run).map_err(run_error));
    let _ = std::fs::remove_file(&cmd_path);
    let output = result?;
    if !output.status.success() {
        let _ = std::fs::remove_file(&part);
        return Err(ReframeError::Ffmpeg(output.stderr.trim().to_string()));
    }
    publish_file(&part, out).map_err(std::io::Error::from)?;

    let receipt = RenderReceipt {
        schema: RECEIPT_SCHEMA.into(),
        plan_hash,
        source_blake3: plan.source_blake3.clone(),
        approver: approval.approver.clone(),
        approved_at: approval.approved_at.clone(),
        mode: plan.mode,
        output: out.display().to_string(),
        output_blake3: blake3_file(out)?,
        output_width: plan.output_width,
        output_height: plan.output_height,
        fps,
        crop_commands: cmds.len(),
        reused: false,
    };
    atomic_write(&rpath, &serde_json::to_vec_pretty(&receipt)?).map_err(std::io::Error::from)?;
    Ok(receipt)
}

/// Whether both paths exist and name the same file.
fn same_existing_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::DetectorInfo;
    use crate::plan::{Keyframe, PlanStats, PLAN_SCHEMA};

    fn kf(t: u64, x: u32, cut: bool) -> Keyframe {
        Keyframe {
            t_ms: t,
            x,
            y: 0,
            center_x: 0.5,
            center_y: 0.5,
            confidence: 0.9,
            source: "face".into(),
            gap: false,
            shot_boundary: cut,
        }
    }

    fn plan(keyframes: Vec<Keyframe>, duration_ms: u64) -> ReframePlan {
        ReframePlan {
            schema: PLAN_SCHEMA.into(),
            source_blake3: "s".into(),
            source_width: 1920,
            source_height: 1080,
            duration_ms,
            target_aspect: "9:16".into(),
            output_width: 1080,
            output_height: 1920,
            crop_width: 606,
            crop_height: 1080,
            interval_ms: 250,
            detector: DetectorInfo {
                model: "m".into(),
                model_sha256: "s".into(),
                license: "l".into(),
                execution_provider: "cpu".into(),
                requested_provider: "cpu".into(),
                fallback_reason: None,
                ort_dylib: "x".into(),
            },
            mode: PlanMode::Tracked,
            fallback: None,
            stats: PlanStats {
                samples: 0,
                face_samples: 0,
                active_speaker_samples: 0,
                saliency_samples: 0,
                manual_samples: 0,
                gap_samples: 0,
                tracked_fraction: 1.0,
                mean_confidence: 1.0,
            },
            keyframes,
            anchors: vec![],
            approval: None,
        }
    }

    #[test]
    fn commands_interpolate_linearly_and_stay_even_and_in_frame() {
        let p = plan(vec![kf(0, 0, true), kf(1000, 1000, false)], 1000);
        let c = crop_commands(&p, 10.0);
        assert!(c.len() >= 9);
        assert_eq!(c.first().unwrap().1, 0);
        for w in c.windows(2) {
            assert!(w[1].1 >= w[0].1);
        }
        for (_, x, _) in &c {
            assert_eq!(x % 2, 0);
            assert!(*x <= 1920 - 606);
        }
        let mid = c.iter().find(|c| c.0 >= 0.5).unwrap();
        assert!((mid.1 as i32 - 500).abs() <= 110, "{}", mid.1);
    }

    #[test]
    fn a_cut_holds_then_jumps_without_interpolating() {
        let p = plan(vec![kf(0, 100, true), kf(1000, 1000, true)], 2000);
        let c = crop_commands(&p, 10.0);
        // value never takes an in-between position
        assert!(c.iter().all(|(_, x, _)| *x == 100 || *x == 1000), "{c:?}");
        assert!(c
            .iter()
            .any(|(t, x, _)| *x == 1000 && (*t - 1.0).abs() < 0.11));
    }

    #[test]
    fn render_refuses_an_unapproved_plan_before_touching_anything() {
        let p = plan(vec![kf(0, 0, true)], 1000);
        let tools = Tools::new("/nonexistent/ffmpeg", "/nonexistent/ffprobe");
        let err = render(
            &tools,
            Path::new("/nonexistent/in.mp4"),
            &p,
            Path::new("/nonexistent/out.mp4"),
            &RenderOptions::default(),
        )
        .unwrap_err();
        assert!(matches!(err, ReframeError::NotApproved(_)), "{err}");
    }
}

#[cfg(test)]
mod command_file_tests {
    use super::{command_file_name, host_video_args_for, same_existing_file};

    #[test]
    fn an_output_name_cannot_add_a_filter() {
        assert_eq!(
            command_file_name("a,hflip;[x]='b':c"),
            "a_hflip__x___b__c.reframe.cmd"
        );
    }

    #[test]
    fn an_output_naming_the_source_is_the_same_file() {
        let dir = std::env::temp_dir().join(format!("reframe-same-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("clip.mp4");
        let other = dir.join("out.mp4");
        std::fs::write(&source, b"x").unwrap();
        assert!(same_existing_file(&source, &source));
        assert!(!same_existing_file(&source, &other));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn default_video_args_name_only_the_encoder_of_their_platform() {
        assert!(!host_video_args_for("linux").contains(&"h264_mf"));
        assert!(!host_video_args_for("macos").contains(&"h264_mf"));
        assert!(host_video_args_for("linux").contains(&"libx264"));
        assert!(host_video_args_for("windows").contains(&"h264_mf"));
    }
}
