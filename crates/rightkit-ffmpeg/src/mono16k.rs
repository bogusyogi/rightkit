//! The first audio stream of a file as 16 kHz mono `f32`: the input of voice activity detection,
//! level envelopes and waveforms. The FFmpeg path is the caller's; there is no `PATH` lookup.
//! Sample 0 is the first decoded sample of the source's audio (container start offsets are not
//! added).

use std::{fmt, io, path::Path, time::Duration};

use crate::{
    decode::{decode_pcm_f32, DecodeOptions},
    runner::RunError,
    verify_ffmpeg_handle, FfmpegBinary, MediaError,
};

/// Sample rate of [`decode_16k_mono`].
pub const MONO_16K_RATE: u32 = 16_000;

/// Why [`decode_16k_mono`] returned no samples.
#[derive(Debug)]
pub enum Mono16kError {
    FfmpegMissing(String),
    /// No variant verified; carries the last variant's refusal.
    Verification(MediaError),
    SourceMissing(String),
    Spawn(io::Error),
    Read(io::Error),
    Decode {
        status: String,
        stderr: String,
    },
    NoAudio,
}

impl fmt::Display for Mono16kError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FfmpegMissing(path) => write!(
                f,
                "ffmpeg path {path} is not a file (no PATH lookup is performed)"
            ),
            Self::Verification(e) => write!(f, "ffmpeg verification failed: {e}"),
            Self::SourceMissing(path) => write!(f, "source {path} does not exist"),
            Self::Spawn(e) => write!(f, "could not start ffmpeg: {e}"),
            Self::Read(e) => write!(f, "reading ffmpeg output: {e}"),
            Self::Decode { status, stderr } => {
                write!(f, "ffmpeg failed to decode audio ({status}): {stderr}")
            }
            Self::NoAudio => f.write_str("source has no decodable audio"),
        }
    }
}

impl std::error::Error for Mono16kError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Verification(e) => Some(e),
            _ => None,
        }
    }
}

/// Decode the first audio stream of `source` to 16 kHz mono samples with the FFmpeg at `ffmpeg`,
/// which must verify as one of `variants` (tried in order). No deadline and no cancellation.
pub fn decode_16k_mono(
    ffmpeg: &Path,
    variants: &[&str],
    source: &Path,
) -> Result<Vec<f32>, Mono16kError> {
    if !ffmpeg.is_file() {
        return Err(Mono16kError::FfmpegMissing(ffmpeg.display().to_string()));
    }
    if !source.is_file() {
        return Err(Mono16kError::SourceMissing(source.display().to_string()));
    }
    // Every variant is tried whatever the one before said: a later variant's build fails an
    // earlier one on its digest, which `verify_first_of` does not step over.
    let mut refused = MediaError::MissingMetadata("variants");
    for variant in variants {
        match verify_ffmpeg_handle(ffmpeg, variant, Duration::from_secs(10)) {
            Ok(binary) => return decode(&binary, source),
            Err(error) => refused = error,
        }
    }
    Err(Mono16kError::Verification(refused))
}

fn decode(binary: &dyn FfmpegBinary, source: &Path) -> Result<Vec<f32>, Mono16kError> {
    let options = DecodeOptions {
        sample_rate: MONO_16K_RATE,
        channels: 1,
        ..DecodeOptions::default()
    }
    .with_audio_stream_index(Some(0));
    let samples = decode_pcm_f32(binary, source, &options).map_err(|err| match err {
        RunError::Spawn(e) => Mono16kError::Spawn(e),
        RunError::Io(e) => Mono16kError::Read(e),
        RunError::Failed {
            status,
            stderr_tail,
        } => {
            let stderr = stderr_tail.trim().to_string();
            if stderr.contains("matches no streams") || stderr.contains("Stream map") {
                Mono16kError::NoAudio
            } else {
                Mono16kError::Decode {
                    status: status.to_string(),
                    stderr,
                }
            }
        }
        // No deadline or cancel token is set, so these cannot occur.
        other => Mono16kError::Read(io::Error::other(other.to_string())),
    })?;
    if samples.is_empty() {
        return Err(Mono16kError::NoAudio);
    }
    Ok(samples)
}

/// Whole milliseconds of `samples` at 16 kHz mono, rounded to nearest.
pub fn mono16k_duration_ms(samples: usize) -> u64 {
    (samples as u64 * 1_000 + 8_000) / 16_000
}
