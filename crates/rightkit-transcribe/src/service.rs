//! The words, from the shared speech service.

use std::path::Path;
use std::time::{Duration, Instant};

use rightkit_speech_client::{
    batch_stall_timeout, default_suite_root, transcribe_via_service_with, CancelToken, ClientError,
    TranscribeOptions,
};
use rightkit_transcript::TimedWord;

use crate::{Event, NoService, Options, TranscribeError};

pub(crate) struct Reply {
    pub words: Vec<TimedWord>,
    pub engine: String,
    pub took: Duration,
}

pub(crate) fn words(
    source: &Path,
    source_blake3: &str,
    audio_ms: u64,
    options: &Options,
) -> Result<Reply, TranscribeError> {
    let Ok(root) = default_suite_root() else {
        return Err(TranscribeError::NoService(NoService::NoSuiteRoot));
    };
    let on_event = options.on_event.clone();
    let mut request = TranscribeOptions::new(batch_stall_timeout(Duration::from_millis(audio_ms)))
        .language(options.language.clone())
        .verbatim()
        .request_id(format!(
            "{}-{source_blake3}-verbatim",
            options.request_prefix
        ))
        .on_progress(move |p| {
            if let Some(f) = &on_event {
                f(&Event::Service(p));
            }
        });
    if let Some(flag) = &options.cancel {
        request = request.cancel_token(CancelToken::from(flag.clone()));
    }
    options.report(Event::Submitting);
    let started = Instant::now();
    // Verbatim: a host that cuts fillers from the audio must never get cleaned-up words.
    match transcribe_via_service_with(&root, options.host, source, &mut request) {
        Ok(result) => Ok(Reply {
            words: result.transcript.words,
            // Only the reply's own provenance, never discovery-record metadata or a locally
            // appended mode suffix: the service owns the verbatim label.
            engine: result.engine.ok_or(TranscribeError::NoEngineLabel)?,
            took: started.elapsed(),
        }),
        Err(ClientError::Cancelled) => Err(TranscribeError::Cancelled),
        Err(ClientError::NoService) => Err(TranscribeError::NoService(NoService::NotRunning)),
        Err(error) => Err(TranscribeError::Service(error)),
    }
}
