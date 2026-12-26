//! The first audio stream of a file as 16 kHz mono `f32`: the input of voice activity detection,
//! level envelopes and waveforms. The FFmpeg path is the caller's; there is no `PATH` lookup.
//! Sample 0 is the first decoded sample of the source's audio (container start offsets are not
//! added).

use std::{
    fmt,
    io::{self, Read},
    path::Path,
    thread,
    time::Duration,
};

use crate::{
    decode::{decode_command, decode_pcm_f32, DecodeOptions, Sample},
    runner::{spawn_streaming, RunError, StdioMode, StdioPolicy},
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
    with_verified(ffmpeg, variants, source, |binary| decode(binary, source))
}

/// [`decode_16k_mono`] for long sources: the samples go to `each`, in order and in pieces, as FFmpeg
/// writes them, so an hour of audio is never held at once. Returns how many there were. No deadline
/// and no cancellation.
pub fn stream_16k_mono(
    ffmpeg: &Path,
    variants: &[&str],
    source: &Path,
    each: &mut dyn FnMut(&[f32]),
) -> Result<u64, Mono16kError> {
    with_verified(ffmpeg, variants, source, |binary| {
        stream(binary, source, each)
    })
}

fn with_verified<T>(
    ffmpeg: &Path,
    variants: &[&str],
    source: &Path,
    run: impl FnOnce(&dyn FfmpegBinary) -> Result<T, Mono16kError>,
) -> Result<T, Mono16kError> {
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
            Ok(binary) => return run(&binary),
            Err(error) => refused = error,
        }
    }
    Err(Mono16kError::Verification(refused))
}

fn mono_16k() -> DecodeOptions {
    DecodeOptions {
        sample_rate: MONO_16K_RATE,
        channels: 1,
        ..DecodeOptions::default()
    }
    .with_audio_stream_index(Some(0))
}

/// What a failed FFmpeg run means, from its status and the end of its stderr.
fn failed(status: String, stderr: &str) -> Mono16kError {
    let stderr = stderr.trim().to_string();
    if stderr.contains("matches no streams") || stderr.contains("Stream map") {
        Mono16kError::NoAudio
    } else {
        Mono16kError::Decode { status, stderr }
    }
}

fn decode(binary: &dyn FfmpegBinary, source: &Path) -> Result<Vec<f32>, Mono16kError> {
    let samples = decode_pcm_f32(binary, source, &mono_16k()).map_err(|err| match err {
        RunError::Spawn(e) => Mono16kError::Spawn(e),
        RunError::Io(e) => Mono16kError::Read(e),
        RunError::Failed {
            status,
            stderr_tail,
        } => failed(status.to_string(), &stderr_tail),
        // No deadline or cancel token is set, so these cannot occur.
        other => Mono16kError::Read(io::Error::other(other.to_string())),
    })?;
    if samples.is_empty() {
        return Err(Mono16kError::NoAudio);
    }
    Ok(samples)
}

fn stream(
    binary: &dyn FfmpegBinary,
    source: &Path,
    each: &mut dyn FnMut(&[f32]),
) -> Result<u64, Mono16kError> {
    let cmd = decode_command(source, &mono_16k(), Sample::F32);
    let policy = StdioPolicy {
        stdin: StdioMode::Null,
        stdout: StdioMode::Piped,
        stderr: StdioMode::Piped,
    };
    let mut child = spawn_streaming(binary, &cmd, policy).map_err(|err| match err {
        RunError::Spawn(e) => Mono16kError::Spawn(e),
        other => Mono16kError::Read(io::Error::other(other.to_string())),
    })?;
    let mut stderr = child.take_stderr().expect("stderr piped");
    // Drained on its own thread so FFmpeg never blocks; only the end is kept.
    let errors = thread::spawn(move || {
        let mut tail = Vec::new();
        let mut piece = [0u8; 4096];
        while let Ok(n @ 1..) = stderr.read(&mut piece) {
            tail.extend_from_slice(&piece[..n]);
            let excess = tail.len().saturating_sub(8 * 1024);
            tail.drain(..excess);
        }
        tail
    });
    let mut stdout = child.take_stdout().expect("stdout piped");
    let total = read_f32le(&mut stdout, each).map_err(Mono16kError::Read)?;
    let status = child.wait().map_err(Mono16kError::Read)?;
    let tail = errors.join().unwrap_or_default();
    if !status.success() {
        return Err(failed(status.to_string(), &String::from_utf8_lossy(&tail)));
    }
    if total == 0 {
        return Err(Mono16kError::NoAudio);
    }
    Ok(total)
}

/// Reads little-endian `f32`s to the end and hands them on in pieces; a sample split between two
/// reads is carried over.
fn read_f32le(from: &mut dyn Read, each: &mut dyn FnMut(&[f32])) -> io::Result<u64> {
    let mut bytes = vec![0u8; 64 * 1024];
    let (mut held, mut total) = (0, 0u64);
    loop {
        let n = match from.read(&mut bytes[held..]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        held += n;
        let (whole, rest) = bytes[..held].as_chunks::<4>();
        let samples: Vec<f32> = whole.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let rest = rest.len();
        if !samples.is_empty() {
            total += samples.len() as u64;
            each(&samples);
        }
        bytes.copy_within(held - rest..held, 0);
        held = rest;
    }
    if held != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "decoded output is not a whole number of f32 samples",
        ));
    }
    Ok(total)
}

/// Whole milliseconds of `samples` at 16 kHz mono, rounded to nearest.
pub fn mono16k_duration_ms(samples: usize) -> u64 {
    (samples as u64 * 1_000 + 8_000) / 16_000
}

#[cfg(test)]
mod stream_tests {
    use super::read_f32le;
    use std::io::{self, Read};

    /// Gives at most three bytes a read, so every sample is split.
    struct Threes<'a>(&'a [u8]);

    impl Read for Threes<'_> {
        fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
            let n = self.0.len().min(into.len()).min(3);
            into[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }

    #[test]
    fn samples_split_between_reads_arrive_whole_and_in_order() {
        let want = [0.5f32, -1.0, 0.25, 0.0];
        let bytes: Vec<u8> = want.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut got = Vec::new();
        let n = read_f32le(&mut Threes(&bytes), &mut |p| got.extend_from_slice(p)).unwrap();
        assert_eq!((n, got.as_slice()), (4, &want[..]));
        assert!(read_f32le(&mut Threes(&bytes[..5]), &mut |_| {}).is_err());
    }
}
