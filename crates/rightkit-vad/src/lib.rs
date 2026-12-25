//! # rightkit-vad
//!
//! Product-neutral voice activity detection. Owns the Silero scorer (loaded
//! from a caller-supplied ONNX file or embedded bytes; nothing is downloaded,
//! and a model is bundled only with the `bundled-model` feature), the frame protocol, and the span/chunking policy. Owns no
//! dictation, push-to-talk or command policy: callers decide what a span means.
//!
//! Layers, each usable alone:
//! - [`FrameScorer`]: any per-frame speech-probability source (`Silero` (feature `silero`) or a test double).
//! - [`SpeechScorer`] (feature `silero`): a constructed scorer that reports its
//!   [`Backend`], with an optional energy fallback when Silero cannot load.
//! - [`scores_to_spans`]: Silero `get_speech_timestamps`-shaped hysteresis
//!   (`threshold` start, `neg_threshold` end, `min_speech`, `min_silence`,
//!   `pad`, merge).
//! - [`chunk_spans`]: split/merge spans into decode-sized chunks
//!   (`max_chunk_ms`, `min_chunk_ms`, `merge_gap_ms`).
//! - [`FrameStream`]: lossless streaming carry. Capture callbacks of any size
//!   in, whole 512-sample frames out; the remainder is retained, never
//!   dropped, because Silero is recurrent. A scorer failure yields `None`
//!   ("unknown"), never silence.

pub mod conditioning;
#[cfg(feature = "silero")]
mod scorer;
#[cfg(feature = "silero")]
mod silero;
mod spans;
mod stream;

#[cfg(feature = "silero")]
pub use scorer::{Backend, ScorerBackend, SpeechScorer};
#[cfg(feature = "silero")]
pub use silero::{ExecutionProvider, Silero, SileroOptions, Spinning, Warmup};
pub use spans::{
    chunk_spans, detect, energy_scores, scores_to_spans, ChunkConfig, ResolvedSpans,
    RmsCalibration, Span, SpanOptions, VadConfig,
};
pub use stream::{FrameStream, FrameVerdicts};

/// The Silero VAD v5 16 kHz model (ONNX op 15, MIT; licence in `assets/NOTICE.txt`).
#[cfg(feature = "bundled-model")]
pub const SILERO_VAD_16K: &[u8] = include_bytes!("../assets/silero_vad_16k_op15.onnx");

/// Silero v5 16 kHz frame size (32 ms).
pub const FRAME_SAMPLES: usize = 512;
/// Frame duration in milliseconds.
pub const FRAME_MS: u64 = 32;
/// Required sample rate.
pub const SAMPLE_RATE: u32 = 16_000;

#[derive(Debug)]
pub enum Error {
    Model(String),
    Input(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Model(m) => write!(f, "vad model: {m}"),
            Error::Input(m) => write!(f, "vad input: {m}"),
        }
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;

/// Per-frame speech probability source. Stateful (recurrent) scorers must
/// honour `reset`.
pub trait FrameScorer {
    fn reset(&mut self);
    /// Probability in `[0,1]` for one 512-sample 16 kHz mono frame.
    fn score(&mut self, frame: &[f32; FRAME_SAMPLES]) -> Result<f32>;
}
