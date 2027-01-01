//! Starts ffmpeg for the decoders.

use std::io;
use std::path::Path;
use std::time::Duration;

use rightkit_ffmpeg as rk;

pub(crate) use rightkit_ffmpeg::runner::{StdioMode, StdioPolicy};
pub(crate) use rightkit_ffmpeg::OwnedChild;

/// How long the check of a tool against the approved catalog may take.
const VERIFY_TIMEOUT: Duration = Duration::from_secs(30);

fn to_io(error: rk::RunError) -> io::Error {
    match error {
        rk::RunError::Spawn(e) | rk::RunError::Io(e) => e,
        other => io::Error::other(other.to_string()),
    }
}

/// Starts the editing `ffmpeg`, only when it is an approved export build, with the typed
/// arguments (no shell). Dropping the child stops its process tree.
pub(crate) fn spawn_ffmpeg(
    ffmpeg: &Path,
    cmd: &rk::FfmpegCommand,
    policy: StdioPolicy,
) -> io::Result<OwnedChild> {
    let verified = rk::verify_ffmpeg_handle(ffmpeg, rk::EXPORT_ASS_ZIMG_VARIANT, VERIFY_TIMEOUT)
        .or_else(|_| rk::verify_ffmpeg_handle(ffmpeg, rk::EXPORT_ASS_VARIANT, VERIFY_TIMEOUT))
        .map_err(io::Error::other)?;
    rk::runner::spawn_streaming(&verified, cmd, policy).map_err(to_io)
}
