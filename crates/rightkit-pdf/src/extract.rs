//! Text extraction (ScrapeRight donor: `pdf-extract`, no PDFium dependency).
//!
//! Scanned (image-only) pages yield empty text; callers route those to OCR.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum ExtractError {
    #[error("pdf extract failed: {0}")]
    Failed(String),
    #[error("pdf extractor panicked on malformed input")]
    Panicked,
    #[error("pdf extract ran past its time limit")]
    TimedOut,
}

/// Longest one extraction may run before the caller gets `TimedOut`. The parser thread is not stopped.
const EXTRACT_DEADLINE: Duration = Duration::from_secs(60);

fn guarded<T>(f: impl FnOnce() -> Result<T, pdf_extract::OutputError>) -> Result<T, ExtractError> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(ExtractError::Failed(e.to_string())),
        Err(_) => Err(ExtractError::Panicked),
    }
}

/// Runs `f` on a worker thread and waits at most `deadline` for its result.
fn bounded<T, F>(deadline: Duration, f: F) -> Result<T, ExtractError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, pdf_extract::OutputError> + Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new().spawn(move || {
        // The send fails only when the caller has already stopped waiting.
        let _ = tx.send(guarded(f));
    });
    if let Err(e) = spawned {
        return Err(ExtractError::Failed(e.to_string()));
    }
    match rx.recv_timeout(deadline) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout) => Err(ExtractError::TimedOut),
        // The worker ended without a result, so the closure panicked outside `guarded`.
        Err(RecvTimeoutError::Disconnected) => Err(ExtractError::Panicked),
    }
}

/// Whole-document text, trimmed.
pub fn extract_text(bytes: &[u8]) -> Result<String, ExtractError> {
    let owned = bytes.to_vec();
    bounded(EXTRACT_DEADLINE, move || {
        pdf_extract::extract_text_from_mem(&owned)
    })
    .map(|t| t.trim().to_string())
}

/// Text per page in page order (index 0 is page 1).
pub fn extract_text_by_pages(bytes: &[u8]) -> Result<Vec<String>, ExtractError> {
    let owned = bytes.to_vec();
    bounded(EXTRACT_DEADLINE, move || {
        pdf_extract::extract_text_from_mem_by_pages(&owned)
    })
    .map(|pages| pages.into_iter().map(|t| t.trim().to_string()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_inside_the_deadline_returns_its_value() {
        let result = bounded(Duration::from_secs(10), || Ok(String::from("done")));
        assert_eq!(result.ok().as_deref(), Some("done"));
    }

    #[test]
    fn work_past_the_deadline_is_reported_as_timed_out() {
        // The worker waits on a channel this test keeps open, so it cannot finish before the deadline.
        let (_release, parked) = mpsc::channel::<()>();
        let result = bounded(Duration::from_millis(20), move || {
            let _ = parked.recv();
            Ok(String::from("late"))
        });
        assert!(matches!(result, Err(ExtractError::TimedOut)));
    }
}
