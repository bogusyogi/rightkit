//! The speech client. Speech belongs to HeardRight (Adrian, 2026-10-30:
//! "no one is supposed to use models directly anyways, only hr owns speech and every connects
//! through hr"). This crate runs no speech model and installs none: the words come from the
//! machine's shared speech service through `rightkit-speech-client`, and with no service
//! available the call fails with [`HEARDRIGHT_REQUIRED`]. There is no in-process engine and no
//! silent fallback.
//!
//! The service is asked for verbatim words (the app's transcript policy; a filler-stripped
//! transcript would be a silent quality change). An installed HeardRight is started when none is
//! running, as `rightkit-speech-client` does for every app. The audio file reaches HeardRight's
//! local process over the current user's socket or pipe; nothing leaves the machine.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use rightkit_speech_client::{
    default_suite_root, preflight_file, read_live_record, transcribe_via_service_with, CancelToken,
    ClientError, FileTranscriptResult, HostRole, Progress, QueueReason, StageInput, TimedWord,
    TranscribeOptions,
};
use rightkit_transcript::{group_words, to_srt, to_timing_json, to_vtt, GroupRules, Newline};

const TARGET: &str = "orthic_speech";

/// The text a job fails with when HeardRight is not available.
pub const HEARDRIGHT_REQUIRED: &str = "HeardRight required: speech runs only in HeardRight and no speech service is running. Install and start HeardRight, then retry.";

/// Progress percentages: waiting for the service, then the decode range.
const PCT_WAITING: u8 = 60;
const PCT_RUNNING_MIN: u8 = 70;
const PCT_RUNNING_SPAN: f32 = 25.0;
/// Bytes per second of the 16 kHz mono 16-bit WAV the audio stage hands over.
const WAV_BYTES_PER_SECOND: u64 = 32_000;
/// A word never ends sooner than this after it starts (one 80 ms frame).
const WORD_FLOOR_MS: u64 = 80;

/// Transcription result. `srt`, `vtt` and `raw_json` are `None` only when the service returned
/// no timed words. `detected_lang` is the code the service reports, `"en"` when it reports none.
#[derive(Debug)]
pub struct AsrOutput {
    pub text: String,
    pub srt: Option<String>,
    pub vtt: Option<String>,
    /// `{"segments": [...cues], "words": [...]}`: the word-level timings that feed SRT/VTT, for
    /// timestamp seeking and playback highlighting.
    pub raw_json: Option<String>,
    pub detected_lang: Option<String>,
    /// Provenance for the JSON sidecar and history: `heardright:<engine label>`.
    pub backend: String,
}

static HOST_ROLE: std::sync::OnceLock<HostRole> = std::sync::OnceLock::new();

/// Name this app to the speech service. Set once at the start of the engine process.
pub(crate) fn set_host_role(role: HostRole) {
    HOST_ROLE.get_or_init(|| role);
}

fn host_role() -> HostRole {
    HOST_ROLE.get().copied().unwrap_or(HostRole::Neutral)
}

/// True when a speech service is live under the machine's suite root right now.
pub fn service_running() -> bool {
    default_suite_root()
        .ok()
        .is_some_and(|root| read_live_record(&root).is_some())
}

/// Transcribe a 16 kHz mono WAV through HeardRight under the machine's suite root.
pub fn transcribe(
    wav: &Path,
    cancel: &AtomicBool,
    progress: &dyn Fn(u8, &str),
) -> Result<AsrOutput, String> {
    match default_suite_root() {
        Ok(root) => transcribe_at(&root, wav, cancel, progress),
        Err(e) => Err(format!(
            "{HEARDRIGHT_REQUIRED} The shared suite folder is not available ({e})."
        )),
    }
}

/// As [`transcribe`] under an explicit suite root (tests pass a temp root).
pub fn transcribe_at(
    root: &Path,
    wav: &Path,
    cancel: &AtomicBool,
    progress: &dyn Fn(u8, &str),
) -> Result<AsrOutput, String> {
    let wav_src =
        std::fs::canonicalize(wav).map_err(|e| format!("audio path not resolvable: {e}"))?;
    // Host-enforced input checks a client can make (UTF-8 path, existing absolute path).
    preflight_file(&wav_src).map_err(|e| format!("input check failed before sending: {e}"))?;
    // A queue host reports Queued/Running and is gone only when its record goes, so the stall
    // limit only has to cover a pre-queue host that sends nothing until the result.
    let audio_seconds = std::fs::metadata(&wav_src)
        .map(|m| m.len() / WAV_BYTES_PER_SECOND)
        .unwrap_or(0);
    let stall = Duration::from_secs(600) + Duration::from_secs(audio_seconds.saturating_mul(2));

    // Run the blocking client call on a worker thread; this thread forwards progress to the
    // caller's callback and bridges the cancel flag.
    let token = CancelToken::new();
    let (tx, rx) = mpsc::channel::<Progress>();
    let worker_token = token.clone();
    let root = root.to_path_buf();
    let worker = std::thread::Builder::new()
        .name("ingest-speech".into())
        .spawn(move || -> Result<FileTranscriptResult, ClientError> {
            let mut opts = TranscribeOptions::new(stall)
                .verbatim()
                // The host may not read every place this app can, so the client submits a
                // staged copy and removes it when the call ends.
                .stage(StageInput::Always)
                .cancel_token(worker_token)
                .on_progress(move |p| {
                    if !matches!(p, Progress::Waiting { .. }) {
                        let _ = tx.send(p.clone());
                    }
                });
            transcribe_via_service_with(&root, host_role(), &wav_src, &mut opts)
        })
        .map_err(|e| format!("could not start the speech client thread: {e}"))?;

    loop {
        if cancel.load(Ordering::SeqCst) {
            // Closing the connection does not stop a queued job on the host.
            tracing::info!(target: TARGET, "cancel requested; HeardRight may still finish this job");
            token.cancel();
            // Return now: connecting blocks, and the worker sees the token and exits on its own.
            return Err("cancelled".into());
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(event) => {
                if let Some((pct, message)) = describe_progress(&event) {
                    progress(pct, &message);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            // The worker finished and dropped the sender (all queued events drained first).
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }

    let outcome = worker
        .join()
        .map_err(|_| "the HeardRight speech client thread panicked".to_string())?;
    match outcome {
        Ok(_) if cancel.load(Ordering::SeqCst) => Err("cancelled".into()),
        Ok(result) => {
            tracing::info!(
                target: TARGET,
                words = result.transcript.words.len(),
                engine = result.engine.as_deref().unwrap_or("unknown"),
                "HeardRight transcription complete"
            );
            Ok(map_result(&result))
        }
        Err(ClientError::Cancelled) => Err("cancelled".into()),
        Err(_) if cancel.load(Ordering::SeqCst) => Err("cancelled".into()),
        Err(ClientError::NoService | ClientError::NoLiveHost) => Err(HEARDRIGHT_REQUIRED.into()),
        Err(e) => Err(format!("HeardRight speech service: {e}")),
    }
}

/// Map a client progress event to a `(percent, message)` stage line. `None` for events that
/// carry nothing worth showing.
fn describe_progress(event: &Progress) -> Option<(u8, String)> {
    match event {
        Progress::StartingHost => Some((PCT_WAITING, "starting HeardRight".to_string())),
        Progress::Queued {
            position, reason, ..
        } => {
            let message = match reason {
                QueueReason::DictationActive => format!(
                    "waiting for HeardRight (paused for dictation, position {})",
                    position + 1
                ),
                QueueReason::LoadingModel => {
                    "waiting for HeardRight (loading the model)".to_string()
                }
                _ => format!("waiting for HeardRight (position {})", position + 1),
            };
            Some((PCT_WAITING, message))
        }
        Progress::Running { fraction, .. } => Some(running(*fraction)),
        // Minor-1/2 hosts report a plain fraction through `Host`.
        Progress::Host(p) if p.fraction.is_some() => Some(running(p.fraction)),
        _ => None,
    }
}

fn running(fraction: Option<f32>) -> (u8, String) {
    match fraction {
        Some(f) if f.is_finite() => {
            let f = f.clamp(0.0, 1.0);
            (
                PCT_RUNNING_MIN + (f * PCT_RUNNING_SPAN).round() as u8,
                "transcribing (HeardRight)".to_string(),
            )
        }
        _ => (75, "transcribing (HeardRight)".to_string()),
    }
}

fn map_result(result: &FileTranscriptResult) -> AsrOutput {
    let backend = match result.engine.as_deref() {
        Some(engine) if !engine.is_empty() => format!("heardright:{engine}"),
        _ => "heardright".to_string(),
    };
    map_words(
        &result.transcript.text,
        &result.transcript.words,
        result.language.clone(),
        backend,
    )
}

/// The service's words as the app's cues and exports. Words are trimmed and empty ones
/// dropped; each ends no sooner than one frame after it starts and never past the next word's
/// start (unless the frame floor is later); cues close on sentence-final punctuation, a word
/// count, a duration or a gap (`rightkit_transcript::group_words`).
fn map_words(
    text: &str,
    words: &[TimedWord],
    language: Option<String>,
    backend: String,
) -> AsrOutput {
    let mut timed: Vec<TimedWord> = words
        .iter()
        .filter(|w| !w.text.trim().is_empty())
        .map(|w| TimedWord::new(w.text.trim(), w.start_ms, w.end_ms))
        .collect();
    for i in 0..timed.len() {
        let floor = timed[i].start_ms + WORD_FLOOR_MS;
        let mut end = timed[i].end_ms.max(floor);
        if let Some(next) = timed.get(i + 1) {
            end = end.min(next.start_ms.max(floor));
        }
        timed[i].end_ms = end;
    }
    let (srt, vtt, raw_json) = if timed.is_empty() {
        (None, None, None)
    } else {
        let cues = group_words(&timed, &GroupRules::default());
        let nonempty = |v: String| (!v.trim().is_empty() && v.trim() != "WEBVTT").then_some(v);
        (
            nonempty(to_srt(&cues, Newline::Lf)),
            nonempty(to_vtt(&cues, Newline::Lf)),
            Some(to_timing_json(&cues, &timed)),
        )
    };
    AsrOutput {
        text: text.to_string(),
        srt,
        vtt,
        raw_json,
        // The earlier local engine reported "en"; keep that when the service gives no language.
        detected_lang: language.or_else(|| Some("en".to_string())),
        backend,
    }
}
