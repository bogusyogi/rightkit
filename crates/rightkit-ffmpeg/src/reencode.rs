//! Re-encode one still or one video at a chosen quality: JPEG and PNG stills, MP4 and MOV video
//! (H.264 by the platform's hardware encoder the build lists, else the software one it lists).
//!
//! Moved from Pulse's `engine/src/compress.rs` (bogusyogi/pulse#202, #643). This module builds the
//! argument list and runs the verified FFmpeg under a [`LifecyclePolicy`]; the plan, the temporary
//! file and the publishing of the result belong to the caller.

use std::ffi::OsString;
use std::fmt;
use std::path::Path;
use std::time::Duration;

use crate::{
    pick_h264, run_ffmpeg, CancellationToken, EncoderInventory, FfmpegBinary, LifecyclePolicy,
    ProcessOutcome, VerifiedFfmpeg,
};

/// What to write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReencodeKind {
    Jpeg,
    Png,
    Mp4,
    Mov,
}

impl ReencodeKind {
    /// MP4 and MOV need an H.264 encoder and carry audio; JPEG and PNG write one frame.
    pub const fn is_video(self) -> bool {
        matches!(self, Self::Mp4 | Self::Mov)
    }
}

/// How the output is scaled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReencodeResize {
    /// The source's size; a video's odd side loses one pixel, which H.264 needs.
    Keep,
    /// Longest side at most this many pixels, never enlarged; even sizes for a video.
    MaxDimension(u32),
    /// Both sides scaled by this percent (rounded down to an even size).
    ScalePercent(u16),
}

/// Why a re-encode could not run or did not finish.
#[derive(Debug)]
pub enum ReencodeError {
    /// `ffmpeg -encoders` could not be listed.
    EncoderList(String),
    /// The build lists no H.264 encoder usable here.
    NoH264Encoder,
    /// The lifecycle policy was refused.
    Policy(String),
    /// The run passed the time limit and was stopped.
    TimedOut,
    /// The cancellation token was set and the run was stopped.
    Cancelled,
    /// FFmpeg ran and exited with failure.
    Failed,
    /// FFmpeg could not be started or waited on.
    Run(String),
}

impl fmt::Display for ReencodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EncoderList(e) => write!(f, "could not list FFmpeg's encoders ({e})"),
            Self::NoH264Encoder => f.write_str("this FFmpeg has no H.264 encoder"),
            Self::Policy(e) => f.write_str(e),
            Self::TimedOut => f.write_str("the re-encode took too long and was stopped"),
            Self::Cancelled => f.write_str("the re-encode was cancelled"),
            Self::Failed => f.write_str("FFmpeg could not re-encode this file"),
            Self::Run(e) => write!(f, "FFmpeg could not run ({e})"),
        }
    }
}

impl std::error::Error for ReencodeError {}

/// The H.264 encoder for a video re-encode on `os` (`std::env::consts::OS`): the platform's own
/// hardware encoder (VideoToolbox, Media Foundation) or the software one the build lists. NVENC is
/// not tried, because it needs a qualified probe this path does not run.
pub fn pick_reencode_encoder(
    ffmpeg: &dyn FfmpegBinary,
    os: &str,
) -> Result<&'static str, ReencodeError> {
    let inventory = EncoderInventory::probe(ffmpeg, Duration::from_secs(10))
        .map_err(|e| ReencodeError::EncoderList(e.to_string()))?;
    pick_h264(&inventory, os, &mut |name| name != "h264_nvenc").ok_or(ReencodeError::NoH264Encoder)
}

/// The `-vf` value for `resize`. H.264 in `yuv420p` takes even sizes only, so a video gets them
/// whatever the source has.
fn resize_filter(kind: ReencodeKind, resize: ReencodeResize) -> Option<String> {
    match resize {
        ReencodeResize::Keep if kind.is_video() => {
            Some("scale=trunc(iw/2)*2:trunc(ih/2)*2".to_string())
        }
        ReencodeResize::Keep => None,
        ReencodeResize::MaxDimension(n) => {
            let [w, h] = ["iw", "ih"].map(|side| {
                if kind.is_video() {
                    format!("trunc(min({n},{side})/2)*2")
                } else {
                    format!("min({n},{side})")
                }
            });
            Some(format!(
                "scale='if(gt(iw,ih),{w},-2)':'if(gt(iw,ih),-2,{h})'"
            ))
        }
        ReencodeResize::ScalePercent(p) => Some(format!("scale=trunc(iw*{p}/200)*2:-2")),
    }
}

fn quality_args(kind: ReencodeKind, quality: u8, encoder: Option<&str>) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();
    match kind {
        ReencodeKind::Jpeg => {
            // mjpeg qscale runs 2 (best) to 31 (worst).
            let q = 31 - (u32::from(quality) * 29 + 50) / 100;
            args.extend(["-q:v".into(), q.clamp(2, 31).to_string().into()]);
        }
        ReencodeKind::Png => {
            args.extend(["-compression_level".into(), "9".into()]);
        }
        ReencodeKind::Mp4 | ReencodeKind::Mov => {
            let encoder = encoder.unwrap_or("");
            args.extend(["-c:v".into(), encoder.into()]);
            match encoder {
                // VideoToolbox: -q:v 1 to 100, higher keeps more.
                "h264_videotoolbox" => {
                    args.extend(["-q:v".into(), quality.max(1).to_string().into()]);
                }
                // Media Foundation: a quality rate control (without one it encodes at a tiny rate).
                "h264_mf" => {
                    args.extend([
                        "-rate_control".into(),
                        "quality".into(),
                        "-quality".into(),
                        quality.max(1).to_string().into(),
                    ]);
                }
                _ => {
                    let crf = 51 - u32::from(quality) * 33 / 100;
                    args.extend(["-crf".into(), crf.to_string().into()]);
                }
            }
            args.extend(["-pix_fmt".into(), "yuv420p".into()]);
            args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "128k".into()]);
            if kind == ReencodeKind::Mp4 {
                args.extend(["-movflags".into(), "+faststart".into()]);
            }
        }
    }
    args
}

/// The FFmpeg arguments (without the program) that write `output` from `input`: no overwrite
/// (`-n`), the input's metadata kept, an optional scale, one frame for a still, then the
/// per-format quality arguments. `quality` is 1 to 100 (higher keeps more) and is clamped to that;
/// `encoder` is the H.264 encoder name from [`pick_reencode_encoder`] and is used for video only.
pub fn reencode_args(
    input: &Path,
    output: &Path,
    kind: ReencodeKind,
    quality: u8,
    resize: ReencodeResize,
    encoder: Option<&str>,
) -> Vec<OsString> {
    let quality = quality.clamp(1, 100);
    let mut args: Vec<OsString> = vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-loglevel".into(),
        "error".into(),
        "-n".into(),
        "-i".into(),
        input.as_os_str().to_owned(),
        "-map_metadata".into(),
        "0".into(),
    ];
    if let Some(filter) = resize_filter(kind, resize) {
        args.extend(["-vf".into(), filter.into()]);
    }
    if !kind.is_video() {
        args.extend(["-frames:v".into(), "1".into()]);
    }
    args.extend(quality_args(kind, quality, encoder));
    args.push(output.as_os_str().to_owned());
    args
}

/// Run `ffmpeg` with `args` (from [`reencode_args`]), polling every 200 ms and giving a stopped
/// process 5 s to exit. `Ok(())` only for a process that exited successfully; the caller deletes
/// its temporary output on any error.
pub fn run_reencode(
    ffmpeg: &VerifiedFfmpeg,
    args: &[OsString],
    limit: Duration,
    cancel: &CancellationToken,
) -> Result<(), ReencodeError> {
    let policy = LifecyclePolicy::new(limit, Duration::from_millis(200), Duration::from_secs(5))
        .map_err(|e| ReencodeError::Policy(e.to_string()))?;
    match run_ffmpeg(ffmpeg, args, &policy, cancel) {
        Ok(ProcessOutcome::Exited(status)) if status.success() => Ok(()),
        Ok(ProcessOutcome::TimedOut { .. }) => Err(ReencodeError::TimedOut),
        Ok(ProcessOutcome::Cancelled { .. }) => Err(ReencodeError::Cancelled),
        Ok(_) => Err(ReencodeError::Failed),
        Err(e) => Err(ReencodeError::Run(e.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(kind: ReencodeKind, resize: ReencodeResize) -> Option<String> {
        let args = reencode_args(Path::new("in"), Path::new("out"), kind, 80, resize, None);
        let at = args.iter().position(|arg| arg == "-vf")?;
        Some(args[at + 1].to_string_lossy().into_owned())
    }

    #[test]
    fn a_video_gets_even_sides_and_a_still_keeps_its_own() {
        for kind in [ReencodeKind::Mp4, ReencodeKind::Mov] {
            assert_eq!(
                filter(kind, ReencodeResize::Keep).as_deref(),
                Some("scale=trunc(iw/2)*2:trunc(ih/2)*2")
            );
            assert_eq!(
                filter(kind, ReencodeResize::MaxDimension(1280)).as_deref(),
                Some("scale='if(gt(iw,ih),trunc(min(1280,iw)/2)*2,-2)':'if(gt(iw,ih),-2,trunc(min(1280,ih)/2)*2)'")
            );
        }
        for kind in [ReencodeKind::Jpeg, ReencodeKind::Png] {
            assert_eq!(filter(kind, ReencodeResize::Keep), None);
            assert_eq!(
                filter(kind, ReencodeResize::MaxDimension(1280)).as_deref(),
                Some("scale='if(gt(iw,ih),min(1280,iw),-2)':'if(gt(iw,ih),-2,min(1280,ih))'")
            );
        }
    }
}
