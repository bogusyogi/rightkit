//! Starts ffmpeg and ffprobe for the render checks.

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::Output;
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

/// Starts `ffprobe`, only when it is an approved build. Arguments are kept as paths, so one that
/// is not UTF-8 passes through unchanged.
pub(crate) fn spawn_ffprobe<I, S>(
    ffprobe: &Path,
    args: I,
    policy: StdioPolicy,
) -> io::Result<OwnedChild>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut cmd = rk::FfmpegCommand::new();
    for arg in args {
        cmd.path(Path::new(arg.as_ref()));
    }
    let verified = rk::verify_ffprobe_handle(ffprobe, rk::DECODE_VARIANT, VERIFY_TIMEOUT)
        .map_err(io::Error::other)?;
    rk::runner::spawn_streaming(&verified, &cmd, policy).map_err(to_io)
}

/// Waits for `child` and returns what it wrote. Stdout and stderr are drained
/// concurrently through RightKit byte captures, so a full pipe on one stream cannot stall
/// the other. A stream the caller did not pipe is simply empty. The wait closes stdin
/// first, as `Child::wait_with_output` does.
pub(crate) fn wait_with_output(mut child: OwnedChild) -> io::Result<Output> {
    use rightkit_child_process::OutputCapture;
    child.close_stdin();
    let mut stdout = child
        .take_stdout()
        .map(|pipe| OutputCapture::try_capture(pipe, usize::MAX))
        .transpose()?;
    let mut stderr = child
        .take_stderr()
        .map(|pipe| OutputCapture::try_capture(pipe, usize::MAX))
        .transpose()?;
    let status = child.wait()?;
    let stdout_bytes = stdout
        .as_mut()
        .map(|capture| capture.finish().bytes)
        .unwrap_or_default();
    let stderr_bytes = stderr
        .as_mut()
        .map(|capture| capture.finish().bytes)
        .unwrap_or_default();
    for capture in [stdout.as_ref(), stderr.as_ref()].into_iter().flatten() {
        if let Some(error) = capture.take_error() {
            return Err(error);
        }
    }
    Ok(Output {
        status,
        stdout: stdout_bytes,
        stderr: stderr_bytes,
    })
}
