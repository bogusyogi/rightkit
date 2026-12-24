//! The native adapter for [`crate::compression`]: compress one file into a separate copy with a
//! catalog-verified FFmpeg (feature `encode`).
//!
//! Moved from Pulse's `engine/src/compress.rs` (bogusyogi/pulse#202, #643). The plan, its checks and
//! its lifecycle are [`crate::compression`]; the FFmpeg arguments and the run are
//! `rightkit_ffmpeg::reencode`. This module supplies what those two leave to an adapter: source and
//! output evidence, the output folder and a name that replaces nothing, the temporary file, the
//! revalidation of the original, the "not smaller" rule and the exclusive publish.
//!
//! The result is always a separate file in `<source folder>/<output_folder_name>`: the original is
//! never opened for writing, renamed or replaced, and an output name that exists is never replaced
//! either. Savings are measured from the written file. A result that is not smaller than the
//! original is deleted and reported as such. Nothing changes unless this returns `Ok`.
//!
//! Errors are values, not wording: the caller decides what the person reads.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_ffmpeg::reencode::{
    ReencodeError, ReencodeKind, ReencodeResize, pick_reencode_encoder, reencode_args, run_reencode,
};
use rightkit_ffmpeg::{CancellationToken, VerifiedFfmpeg};

use crate::compression::{
    CompressionFailureReason, CompressionFormat, CompressionPlan, CompressionPlanError,
    CompressionRequest, FileIdentity, MediaKind, OutputEvidence, ResizePolicy, SourceEvidence,
};

/// One file to compress. The caller has already checked that `source` is absolute, picked the
/// format and clamped the quality (1 to 100).
pub struct CompressRun<'a> {
    pub source: &'a Path,
    pub format: CompressionFormat,
    pub quality: u8,
    pub resize: ResizePolicy,
    /// Folder, beside the original, that holds the copies.
    pub output_folder_name: &'a str,
    /// The temporary file is `<temp_prefix>-<process id>.<extension>` in the output folder.
    pub temp_prefix: &'a str,
    /// A video encode that runs longer than this is stopped and its partial file deleted.
    pub video_limit: Duration,
}

/// The written copy, measured from the files on disk.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Compressed {
    pub source: PathBuf,
    pub output: PathBuf,
    pub source_bytes: u64,
    pub output_bytes: u64,
    /// The original's size minus the written file's. Never an estimate.
    pub saved_bytes: u64,
}

/// Why nothing was kept. Every variant means the original is untouched and no temporary or
/// partial output remains.
#[derive(Debug)]
pub enum CompressRunError {
    /// The format is not one the FFmpeg re-encode writes (JPEG, PNG, MP4, MOV).
    UnsupportedFormat,
    /// The source has no parent folder.
    NoFolder,
    /// The source could not be read (gone).
    SourceGone,
    /// The plan refused the request.
    Plan(CompressionPlanError),
    /// The caller's FFmpeg resolver refused; its message, unchanged.
    Ffmpeg(String),
    /// `ffmpeg -encoders` could not be listed; the cause.
    EncoderList(String),
    /// The build lists no usable H.264 encoder.
    NoH264Encoder,
    /// The output folder could not be made; the cause.
    OutputFolder(String),
    /// The source's file name is not UTF-8.
    BadName,
    /// The plan would not start encoding.
    CouldNotStart,
    /// The lifecycle policy was refused; the cause.
    Policy(String),
    /// The run passed `video_limit`.
    TimedOut,
    /// The cancellation token was set.
    Cancelled,
    /// FFmpeg exited with failure.
    EncodeFailed,
    /// FFmpeg could not be started; the cause.
    Run(String),
    /// The original changed while it was compressed.
    SourceChanged,
    /// FFmpeg wrote no file.
    WroteNothing,
    /// The copy is empty or not smaller than the original.
    NotSmaller,
    /// The plan would not start publishing.
    CouldNotFinish,
    /// The output name appeared meanwhile; nothing was replaced.
    NameAppeared,
    /// The exclusive rename failed; the cause.
    Publish(String),
    /// The published file could not be read; the cause.
    Stat(String),
    /// The published file failed the plan's final check and was removed.
    OutputInvalid,
    /// The plan's final check failed for another reason; the published file was removed.
    FinalFailed(CompressionFailureReason),
}

impl CompressionFormat {
    /// The formats the FFmpeg re-encode writes, by extension: `jpg`, `jpeg`, `png`, `mp4`, `m4v`,
    /// `mov` (any case). `None` for everything else (HEIC, WebP and MKV are not offered).
    pub fn from_path_extension(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "png" => Some(Self::Png),
            "mp4" | "m4v" => Some(Self::Mp4),
            "mov" => Some(Self::Mov),
            _ => None,
        }
    }
}

fn reencode_kind(format: CompressionFormat) -> Option<ReencodeKind> {
    match format {
        CompressionFormat::Jpeg => Some(ReencodeKind::Jpeg),
        CompressionFormat::Png => Some(ReencodeKind::Png),
        CompressionFormat::Mp4 => Some(ReencodeKind::Mp4),
        CompressionFormat::Mov => Some(ReencodeKind::Mov),
        _ => None,
    }
}

fn reencode_resize(resize: ResizePolicy) -> ReencodeResize {
    match resize {
        ResizePolicy::Keep => ReencodeResize::Keep,
        ResizePolicy::MaxDimension(n) => ReencodeResize::MaxDimension(n),
        ResizePolicy::ScalePercent(p) => ReencodeResize::ScalePercent(p),
    }
}

/// Whether every ancestor of `path` is a real folder (no symlink or reparse point).
fn ancestors_safe(path: &Path) -> bool {
    path.ancestors().skip(1).all(|dir| {
        std::fs::symlink_metadata(dir)
            .map(|m| {
                !m.file_type().is_symlink() && !crate::platform::inspect(dir, &m).is_placeholder
            })
            .unwrap_or(false)
    })
}

fn identity_of(path: &Path, metadata: &std::fs::Metadata) -> Option<FileIdentity> {
    let (dev, ino) = crate::item_actions::ids(path, metadata).ok()?;
    Some(FileIdentity {
        volume_id: dev.to_string(),
        file_id: ino.to_string(),
    })
}

fn source_evidence(path: &Path, kind: MediaKind) -> Result<SourceEvidence, CompressRunError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| CompressRunError::SourceGone)?;
    let native = crate::platform::inspect(path, &metadata);
    Ok(SourceEvidence {
        media_kind: kind,
        logical_bytes: metadata.is_file().then_some(metadata.len()),
        identity: identity_of(path, &metadata),
        is_symlink: metadata.file_type().is_symlink(),
        is_placeholder: native.is_placeholder,
        metadata_complete: metadata.is_file(),
        ancestors_safe: ancestors_safe(path),
    })
}

/// An output name next to no existing file: `<stem> (compressed).<ext>`, then `(compressed 2)`.
pub fn free_output_name(folder: &Path, stem: &str, extension: &str) -> PathBuf {
    let first = folder.join(format!("{stem} (compressed).{extension}"));
    if std::fs::symlink_metadata(&first).is_err() {
        return first;
    }
    (2..1000)
        .map(|n| folder.join(format!("{stem} (compressed {n}).{extension}")))
        .find(|candidate| std::fs::symlink_metadata(candidate).is_err())
        .unwrap_or(first)
}

/// Compress one file into a separate copy. Blocking (a video can take minutes): run it off a UI
/// thread. `resolve_ffmpeg` is called once, after the plan is validated and before anything is
/// written, so a bad file is reported before a missing FFmpeg.
pub fn compress_file(
    run: &CompressRun<'_>,
    resolve_ffmpeg: impl FnOnce() -> Result<VerifiedFfmpeg, String>,
    cancel: &CancellationToken,
) -> Result<Compressed, CompressRunError> {
    let source = run.source;
    let format = run.format;
    let kind = reencode_kind(format).ok_or(CompressRunError::UnsupportedFormat)?;
    let input_folder = source
        .parent()
        .ok_or(CompressRunError::NoFolder)?
        .to_path_buf();
    let output_folder = input_folder.join(run.output_folder_name);

    let evidence = source_evidence(source, format.media_kind())?;
    let mut plan = CompressionPlan::validate(
        CompressionRequest::new(
            source.to_path_buf(),
            input_folder,
            output_folder.clone(),
            format,
            run.quality,
            run.resize,
            None,
        ),
        evidence,
    )
    .map_err(CompressRunError::Plan)?;

    let ffmpeg = resolve_ffmpeg().map_err(CompressRunError::Ffmpeg)?;
    let encoder = if kind.is_video() {
        Some(
            pick_reencode_encoder(&ffmpeg, std::env::consts::OS).map_err(|e| match e {
                ReencodeError::EncoderList(cause) => CompressRunError::EncoderList(cause),
                _ => CompressRunError::NoH264Encoder,
            })?,
        )
    } else {
        None
    };

    std::fs::create_dir_all(&output_folder)
        .map_err(|e| CompressRunError::OutputFolder(e.to_string()))?;
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or(CompressRunError::BadName)?;
    let extension = format.extension();
    let target = free_output_name(&output_folder, stem, extension);
    let temp = output_folder.join(format!(
        "{}-{}.{extension}",
        run.temp_prefix,
        std::process::id()
    ));
    let _ = std::fs::remove_file(&temp);

    let args: Vec<OsString> = reencode_args(
        source,
        &temp,
        kind,
        run.quality,
        reencode_resize(run.resize),
        encoder,
    );

    plan.begin_encoding()
        .map_err(|_| CompressRunError::CouldNotStart)?;
    let cleanup = |error: CompressRunError| {
        let _ = std::fs::remove_file(&temp);
        Err(error)
    };
    if let Err(error) = run_reencode(&ffmpeg, &args, run.video_limit, cancel) {
        return cleanup(match error {
            ReencodeError::TimedOut => CompressRunError::TimedOut,
            ReencodeError::Cancelled => CompressRunError::Cancelled,
            ReencodeError::Run(cause) => CompressRunError::Run(cause),
            ReencodeError::Policy(cause) => CompressRunError::Policy(cause),
            _ => CompressRunError::EncodeFailed,
        });
    }

    // The original must be the file we planned from; a changed original voids the result.
    let now = match source_evidence(source, format.media_kind()) {
        Ok(now) => now,
        Err(error) => return cleanup(error),
    };
    if now.identity.as_ref() != Some(&plan.source_identity)
        || now.logical_bytes != Some(plan.source_bytes)
    {
        return cleanup(CompressRunError::SourceChanged);
    }
    let Ok(written) = std::fs::metadata(&temp) else {
        return Err(CompressRunError::WroteNothing);
    };
    if written.len() == 0 || written.len() >= plan.source_bytes {
        return cleanup(CompressRunError::NotSmaller);
    }
    plan.begin_publishing()
        .map_err(|_| CompressRunError::CouldNotFinish)?;
    // Publish without replacing: the exclusive rename fails if the name appeared meanwhile.
    if let Err(error) = rightkit_fs::atomic::rename_exclusive(&temp, &target) {
        return cleanup(match error {
            rightkit_fs::FsError::AlreadyExists(_) => CompressRunError::NameAppeared,
            other => CompressRunError::Publish(other.to_string()),
        });
    }
    let published =
        std::fs::symlink_metadata(&target).map_err(|e| CompressRunError::Stat(e.to_string()))?;
    let result = plan.finalize(OutputEvidence {
        path: target.clone(),
        logical_bytes: Some(published.len()),
        identity: identity_of(&target, &published),
        is_regular_file: published.is_file(),
        is_symlink: published.file_type().is_symlink(),
        existed_before_job: false,
        ancestors_safe: ancestors_safe(&target),
    });
    match result {
        Ok(done) => Ok(Compressed {
            source: done.source,
            output: done.output,
            source_bytes: done.source_bytes,
            output_bytes: done.output_bytes,
            saved_bytes: done.measured_saved_bytes,
        }),
        Err(failure) => {
            // Our own new file failed the final check: remove it, the original is untouched.
            let _ = std::fs::remove_file(&target);
            Err(match failure.reason {
                CompressionFailureReason::OutputInvalid => CompressRunError::OutputInvalid,
                other => CompressRunError::FinalFailed(other),
            })
        }
    }
}

/// The FFmpeg build a host that compresses media ships on this system.
#[cfg(target_os = "macos")]
pub const HOST_VARIANT: &str = rightkit_ffmpeg::EXPORT_ASS_VARIANT;
#[cfg(target_os = "windows")]
pub const HOST_VARIANT: &str = rightkit_ffmpeg::EXPORT_ASS_ZIMG_VARIANT;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub const HOST_VARIANT: &str = rightkit_ffmpeg::DECODE_VARIANT;

/// The formats [`compress_path`] accepts.
pub const FORMATS: [&str; 4] = ["jpeg", "png", "mp4", "mov"];

/// What the host fixes for every compression.
pub struct CompressDefaults<'a> {
    pub quality: u8,
    pub output_folder_name: &'a str,
    pub temp_prefix: &'a str,
    pub video_limit: std::time::Duration,
}

pub enum CompressPathError {
    /// The owner has not switched compression on.
    Off,
    NotAbsolute,
    Run(CompressRunError),
}

/// Compresses the file at `path`, refused unless `enabled`: the owner's switch, which is off until it
/// is set. An unset quality takes the default and any is clamped to 1..=100; `max_dimension` above
/// zero resizes, else the size is kept.
pub fn compress_path(
    enabled: bool,
    path: &str,
    quality: Option<u8>,
    max_dimension: Option<u32>,
    defaults: &CompressDefaults<'_>,
    ffmpeg: impl FnOnce() -> Result<VerifiedFfmpeg, String>,
) -> Result<Compressed, CompressPathError> {
    if !enabled {
        return Err(CompressPathError::Off);
    }
    let source = PathBuf::from(path);
    if !source.is_absolute() {
        return Err(CompressPathError::NotAbsolute);
    }
    let format = CompressionFormat::from_path_extension(&source)
        .ok_or(CompressPathError::Run(CompressRunError::UnsupportedFormat))?;
    let quality = quality.unwrap_or(defaults.quality).clamp(1, 100);
    let resize = match max_dimension {
        Some(n) if n > 0 => ResizePolicy::MaxDimension(n),
        _ => ResizePolicy::Keep,
    };
    compress_file(
        &CompressRun {
            source: &source,
            format,
            quality,
            resize,
            output_folder_name: defaults.output_folder_name,
            temp_prefix: defaults.temp_prefix,
            video_limit: defaults.video_limit,
        },
        ffmpeg,
        &CancellationToken::new(),
    )
    .map_err(CompressPathError::Run)
}

/// The quality used when the caller names none.
pub const DEFAULT_QUALITY: u8 = 75;
/// How long one video compression may run.
pub const VIDEO_LIMIT: Duration = Duration::from_secs(2 * 60 * 60);

/// What an app answers when asked whether it can compress.
#[derive(serde::Serialize)]
pub struct CompressStatus {
    pub enabled: bool,
    pub available: bool,
    pub formats: Vec<&'static str>,
    pub note: Option<String>,
}

/// Compression is available when the owner switched it on and FFmpeg resolves. `off_note` is the
/// host's sentence while it is off; FFmpeg is not looked for then.
pub fn compress_status(
    enabled: bool,
    off_note: &str,
    ffmpeg: impl FnOnce() -> Result<VerifiedFfmpeg, String>,
) -> CompressStatus {
    let (available, note) = if !enabled {
        (false, Some(off_note.to_string()))
    } else {
        match ffmpeg() {
            Ok(_) => (true, None),
            Err(message) => (false, Some(message)),
        }
    };
    CompressStatus {
        enabled,
        available,
        formats: FORMATS.to_vec(),
        note,
    }
}

/// Why no FFmpeg could be used.
pub enum FfmpegMissing {
    /// The program's own path could not be read.
    OwnPath(std::io::Error),
    Resolve(rightkit_ffmpeg::MediaError),
}

/// The approved FFmpeg beside the running program, of the variant [`HOST_VARIANT`].
///
/// # Errors
///
/// Why there is none.
pub fn ffmpeg_beside_app() -> Result<VerifiedFfmpeg, FfmpegMissing> {
    let exe = std::env::current_exe().map_err(FfmpegMissing::OwnPath)?;
    let handle =
        rightkit_ffmpeg::resolve_ffmpeg_handle(&exe, HOST_VARIANT, Duration::from_secs(10))
            .map_err(FfmpegMissing::Resolve)?;
    let rightkit_ffmpeg::ToolHandle::Verified(verified) = handle;
    Ok(verified)
}

#[cfg(test)]
mod gate_tests {
    use super::*;

    fn defaults() -> CompressDefaults<'static> {
        CompressDefaults {
            quality: DEFAULT_QUALITY,
            output_folder_name: "Compressed",
            temp_prefix: ".compress",
            video_limit: VIDEO_LIMIT,
        }
    }

    #[test]
    fn a_compression_that_is_off_is_refused_before_anything_is_read() {
        let refused = compress_path(false, "not/absolute", None, None, &defaults(), || {
            Err("FFmpeg must not be looked for".to_string())
        });
        assert!(matches!(refused, Err(CompressPathError::Off)));
        let on = compress_path(true, "not/absolute", None, None, &defaults(), || {
            Err("FFmpeg must not be looked for".to_string())
        });
        assert!(matches!(on, Err(CompressPathError::NotAbsolute)));
    }
}
