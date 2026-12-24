//! A media file to a [`Transcript`]: word timings and voice activity.
//!
//! The words come from the machine's shared speech service (HeardRight) through
//! `rightkit-speech-client`. This crate runs no speech model and downloads none; with no service
//! the call fails with [`TranscribeError::NoService`].
//!
//! 1. Hash the source (BLAKE3) unless the host already has it.
//! 2. Decode the first audio stream to 16 kHz mono with the host's FFmpeg.
//! 3. Voice activity over the whole file (Silero; energy and zero-crossing fallback, reported).
//! 4. Verbatim words from the service.
//! 5. Contract words ([`rightkit_transcript::finalize_words`]), validated.
//!
//! Millisecond 0 is the first decoded sample of the source's first audio stream; container
//! audio-start offsets are not added. The transcript's language is [`Options::language`], not a
//! detection. Every word the person sees is the host's: progress arrives as [`Event`] values.

mod service;
mod vad;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rightkit_ffmpeg::mono16k::{decode_16k_mono, mono16k_duration_ms, Mono16kError};
use rightkit_speech_client::{ClientError, HostRole, Progress};
use rightkit_transcript::{finalize_words, ModelRef, Span, Transcript, LEGACY_SCHEMA};

pub use rightkit_speech_client;
pub use rightkit_vad::VadConfig;
pub use vad::VadBackend;

/// One step of a run, without wording.
#[derive(Debug)]
pub enum Event<'a> {
    Starting,
    Decoding,
    Decoded {
        audio_ms: u64,
    },
    DetectingVoice,
    VoiceDetected {
        spans: usize,
        backend: VadBackend,
    },
    /// The request is about to go to the speech service.
    Submitting,
    /// What the speech client reports while the request runs.
    Service(&'a Progress),
    Aligning,
    Done,
}

impl Event<'_> {
    /// The stage a progress display names and how far through it the run is, 0 to 1. `None` for a
    /// service report that is no step of the run. A queued or restarting service counts as waiting
    /// for the model.
    pub fn stage(&self) -> Option<(&'static str, f32)> {
        Some(match self {
            Event::Starting => ("ResolvingModel", 0.0),
            Event::Decoding => ("ExtractingAudio", 0.0),
            Event::Decoded { .. } => ("ExtractingAudio", 1.0),
            Event::DetectingVoice => ("DetectingVoice", 0.0),
            Event::VoiceDetected { .. } => ("DetectingVoice", 1.0),
            Event::Submitting => ("Transcribing", 0.0),
            Event::Service(Progress::Queued { .. } | Progress::Reconnecting { .. }) => {
                ("WaitingForModel", 0.0)
            }
            Event::Service(Progress::Running { fraction, .. }) => {
                ("Transcribing", fraction.unwrap_or(0.0))
            }
            Event::Service(Progress::Host(host)) => ("Transcribing", host.fraction.unwrap_or(0.0)),
            Event::Service(_) => return None,
            Event::Aligning => ("Finalizing", 0.0),
            Event::Done => ("Finalizing", 1.0),
        })
    }
}

pub type EventFn = Arc<dyn Fn(&Event<'_>) + Send + Sync>;

/// What the host fixes for a run.
#[derive(Clone)]
pub struct Options {
    /// Who asks the speech service.
    pub host: HostRole,
    /// The request id is `<request_prefix>-<source BLAKE3>-verbatim`: after a restart the same
    /// source re-attaches to its job, or its finished result replays, instead of running again.
    pub request_prefix: String,
    /// The FFmpeg variants the decode accepts, most wanted first.
    pub ffmpeg_variants: Vec<&'static str>,
    /// BCP-47 tag sent to the service and recorded in the transcript.
    pub language: String,
    /// BLAKE3 of the registered source. When `None` the file is hashed here.
    pub source_blake3: Option<String>,
    pub vad: VadConfig,
    pub on_event: Option<EventFn>,
    pub cancel: Option<Arc<AtomicBool>>,
}

impl Options {
    pub fn new(
        host: HostRole,
        request_prefix: impl Into<String>,
        ffmpeg_variants: &[&'static str],
        language: impl Into<String>,
    ) -> Self {
        Self {
            host,
            request_prefix: request_prefix.into(),
            ffmpeg_variants: ffmpeg_variants.to_vec(),
            language: language.into(),
            source_blake3: None,
            vad: VadConfig::default(),
            on_event: None,
            cancel: None,
        }
    }

    fn report(&self, event: Event<'_>) {
        if let Some(f) = &self.on_event {
            f(&event);
        }
    }

    fn check_cancelled(&self) -> Result<(), TranscribeError> {
        match &self.cancel {
            Some(flag) if flag.load(Ordering::SeqCst) => Err(TranscribeError::Cancelled),
            _ => Ok(()),
        }
    }
}

/// What actually ran, for receipts and diagnostics.
#[derive(Debug, Clone)]
pub struct Report {
    pub model_id: String,
    pub model_revision: String,
    pub backend: String,
    pub vad_backend: VadBackend,
    /// Why Silero did not produce the spans, when the energy fallback did.
    pub vad_fallback_reason: Option<String>,
    pub audio_ms: u64,
    pub word_count: usize,
    pub extract: Duration,
    pub vad: Duration,
    pub decode: Duration,
}

/// Why no speech service can be reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoService {
    /// The suite root, where a service would be found, is not available.
    NoSuiteRoot,
    NotRunning,
}

impl std::fmt::Display for NoService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NoSuiteRoot => "the suite root is not available",
            Self::NotRunning => "no speech service is running",
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TranscribeError {
    #[error("no speech service: {0}")]
    NoService(NoService),
    #[error(transparent)]
    Audio(#[from] Mono16kError),
    /// A service error is final.
    #[error("speech service: {0}")]
    Service(ClientError),
    #[error("speech service reply carries no engine label")]
    NoEngineLabel,
    #[error("cancelled")]
    Cancelled,
    #[error("hashing source: {0}")]
    Hash(std::io::Error),
    #[error("produced an invalid transcript: {0}")]
    Invalid(#[from] rightkit_transcript::TranscriptError),
}

/// Transcribe `source` (any media with an audio stream) with the FFmpeg at `ffmpeg`.
pub fn transcribe(
    source: &Path,
    ffmpeg: &Path,
    options: &Options,
) -> Result<(Transcript, Report), TranscribeError> {
    options.report(Event::Starting);
    let source_blake3 = match &options.source_blake3 {
        Some(hash) => hash.clone(),
        None => rightkit_fs::digest::blake3_file(source).map_err(TranscribeError::Hash)?,
    };

    options.report(Event::Decoding);
    let started = Instant::now();
    let samples = decode_16k_mono(ffmpeg, &options.ffmpeg_variants, source)?;
    let extract = started.elapsed();
    let audio_ms = mono16k_duration_ms(samples.len());
    options.report(Event::Decoded { audio_ms });
    options.check_cancelled()?;

    options.report(Event::DetectingVoice);
    let started = Instant::now();
    let voice = vad::detect(&samples, &options.vad);
    let vad_time = started.elapsed();
    options.report(Event::VoiceDetected {
        spans: voice.spans.len(),
        backend: voice.backend,
    });
    options.check_cancelled()?;

    let reply = service::words(source, &source_blake3, audio_ms, options)?;
    // The host does not return its model id or revision; the engine label it replies with is the
    // provenance, and the revision records that the service made the words.
    let model_id = reply.engine;
    let model_revision = "heardright-service".to_string();
    let backend = format!("service:{model_id}");
    // The macOS host reports the TDT duration head's own word ends; the Windows host's ends are
    // inferred from the next word's start and refined with voice activity.
    let inferred_ends = !cfg!(target_os = "macos");

    options.report(Event::Aligning);
    let spans: Vec<Span> = voice
        .spans
        .iter()
        .map(|s| Span {
            start_ms: s.start_ms,
            end_ms: s.end_ms,
        })
        .collect();
    let words = finalize_words(&reply.words, inferred_ends, &spans, audio_ms);
    let transcript = Transcript {
        schema: LEGACY_SCHEMA.to_string(),
        source_blake3,
        language: options.language.clone(),
        duration_ms: audio_ms,
        words,
        vad: spans,
        model: ModelRef {
            id: model_id.clone(),
            revision: model_revision.clone(),
            backend: backend.clone(),
        },
    };
    transcript.validate()?;
    options.report(Event::Done);
    let report = Report {
        model_id,
        model_revision,
        backend,
        vad_backend: voice.backend,
        vad_fallback_reason: voice.fallback_reason,
        audio_ms,
        word_count: transcript.words.len(),
        extract,
        vad: vad_time,
        decode: reply.took,
    };
    Ok((transcript, report))
}

#[cfg(test)]
mod tests {
    use rightkit_speech_client::{Progress, QueueReason};

    use super::Event;

    #[test]
    fn a_queued_or_restarting_service_is_waiting_for_the_model() {
        let queued = Progress::Queued {
            job_id: "j".to_string(),
            position: 0,
            reason: QueueReason::BehindJobs,
        };
        let restarting = Progress::Reconnecting { attempt: 1 };
        let waiting = Some(("WaitingForModel", 0.0));
        assert_eq!(Event::Service(&queued).stage(), waiting);
        assert_eq!(Event::Service(&restarting).stage(), waiting);
        assert_eq!(Event::Service(&Progress::Submitted).stage(), None);
        assert_eq!(Event::Done.stage(), Some(("Finalizing", 1.0)));
    }
}
