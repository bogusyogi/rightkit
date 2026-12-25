//! `transcribe`: one registered source to its saved transcript and audio envelope, as a
//! cancellable job that reports progress events. The words come from `rightkit-transcribe`; the
//! host supplies its speech options and every word the person reads.
//!
//! Requires the `transcribe` feature.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use rightkit_engine_host::env::Env;
use rightkit_ffmpeg::mono16k::stream_16k_mono;
use rightkit_transcribe::{Event, Options, TranscribeError};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::engine::{
    bad, envelope_path, find_source, media_tools, source_duration_ms, transcript_path, write_json,
};
use crate::waveform::RmsEnvelope;
use crate::{Access, Project, ProjectError};

/// What the host fixes for the command.
pub struct TranscribeHost {
    /// The language of a request that names none.
    pub default_language: &'static str,
    /// The speech options for a language. The command fills in the source hash, the cancel flag
    /// and the event callback.
    pub options: fn(&str) -> Options,
    /// The message of a `transcribe.progress` event; `None` for an event that is not shown.
    pub message: fn(&Event<'_>) -> Option<String>,
    /// Why a run failed, in the host's words.
    pub error_text: fn(&TranscribeError) -> String,
}

/// `transcribe {dir, source, language?, job?}`. `register` puts the job id in the host's job
/// registry and returns its guard, held until the command ends, and its cancel flag. A dry run
/// verifies the source and writes nothing.
pub fn m_transcribe<G>(
    dir: &Path,
    params: &Value,
    env: &Env,
    dry_run: bool,
    progress: &mut dyn FnMut(&Value),
    host: &TranscribeHost,
    register: impl FnOnce(&str) -> Result<(G, Arc<AtomicBool>), ProjectError>,
) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        source: String,
        language: Option<String>,
        job: Option<String>,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let p = Project::open(dir, Access::Read)?;
    let record = find_source(&p, &q.source)?.clone();
    let source_path = crate::source::verify_record(&p, &record)?;
    if dry_run {
        return Ok(
            json!({"dry_run": true, "would": {"command": "transcribe", "source": q.source}}),
        );
    }
    let tools = media_tools(env)?;
    let cap_ms = source_duration_ms(p.timeline(), record.id.as_str());
    drop(p);

    let job = q
        .job
        .unwrap_or_else(|| format!("transcribe-{}", std::process::id()));
    let (_guard, cancel) = register(&job)?;

    progress(&json!({"event": "transcribe.started", "job": job, "source": record.id.as_str()}));
    let mut opts = (host.options)(q.language.as_deref().unwrap_or(host.default_language));
    opts.source_blake3 = Some(record.id.as_str().to_string());
    opts.cancel = Some(cancel);
    // Stream the speech stages (including the queued ones) as events: the speech callback may run
    // on other threads, so it feeds a channel this handler drains while the transcription runs on
    // a scoped thread.
    let (tx, rx) = mpsc::channel::<(&'static str, f32, String)>();
    let tx = Mutex::new(tx);
    let message = host.message;
    opts.on_event = Some(Arc::new(move |event: &Event<'_>| {
        if let (Some((stage, fraction)), Some(text), Ok(tx)) =
            (event.stage(), message(event), tx.lock())
        {
            let _ = tx.send((stage, fraction, text));
        }
    }));
    let source_id = record.id.as_str().to_string();
    let outcome = std::thread::scope(|scope| {
        let work =
            scope.spawn(|| rightkit_transcribe::transcribe(&source_path, &tools.ffmpeg, &opts));
        // Drain until the worker is done and nothing is left (never wait on the
        // channel closing: a callback clone may outlive the call).
        loop {
            let (stage, fraction, message) = match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(line) => line,
                Err(_) if work.is_finished() => match rx.try_recv() {
                    Ok(line) => line,
                    Err(_) => break,
                },
                Err(_) => continue,
            };
            progress(&json!({
                "event": "transcribe.progress",
                "job": job,
                "source": source_id,
                "stage": stage,
                "fraction": fraction,
                "message": message,
            }));
        }
        work.join()
    });
    let (mut transcript, report) = outcome
        .map_err(|_| bad("transcription worker panicked"))?
        .map_err(|e| bad(format!("transcription failed: {}", (host.error_text)(&e))))?;
    if let Some(cap) = cap_ms {
        transcript
            .constrain_duration(cap)
            .map_err(|e| bad(format!("transcription failed: {e}")))?;
    }

    // Per-10 ms RMS envelope for the editorial engine's dead-air detector.
    let mut levels = RmsEnvelope::default();
    let envelope = stream_16k_mono(
        &tools.ffmpeg,
        &opts.ffmpeg_variants,
        &source_path,
        &mut |piece| levels.push(piece),
    )
    .ok()
    .map(|_| levels.finish());

    write_json(&transcript_path(dir, record.id.as_str()), &transcript)?;
    if let Some(env_v) = &envelope {
        write_json(&envelope_path(dir, record.id.as_str()), env_v)?;
    }
    progress(&json!({"event": "transcribe.done", "job": job}));
    Ok(json!({
        "status": "transcribed",
        "job": job,
        "source": record.id.as_str(),
        "duration_ms": transcript.duration_ms,
        "words": transcript.words.len(),
        "vad_spans": transcript.vad.len(),
        "model": transcript.model,
        "report": {
            "model_id": report.model_id,
            "backend": report.backend,
            "vad_backend": report.vad_backend.name(),
            "vad_fallback_reason": report.vad_fallback_reason,
            "audio_ms": report.audio_ms,
            "word_count": report.word_count,
            "elapsed_ms": (report.extract + report.vad + report.decode).as_millis() as u64,
        },
        "envelope": envelope.is_some(),
    }))
}
