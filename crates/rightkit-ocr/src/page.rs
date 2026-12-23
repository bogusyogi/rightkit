//! One-page-at-a-time recognition service for a UI host (feature `page`).
//!
//! A host recognizes rendered pages on demand. Native calls are synchronous and cannot be
//! cancelled once entered, so [`PageOcr`] holds one page slot: timed-out callers cannot pile up
//! native workers. It also shares one availability probe between all callers and remembers a
//! proven healthy isolated backend. Every method is bounded and must run inside a Tokio runtime.
//!
//! [`PageOcr::isolated`] runs each request in a short-lived child (see [`crate::worker`]); the
//! host calls [`crate::worker::run_if_requested`] with the same argument first thing in `main`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::{watch, Semaphore};

use crate::worker::{WorkerCommand, WorkerEvent, MAX_INPUT_BYTES, SELF_DEADLINE_EXIT};
use crate::{
    is_backend_unavailable, BackendPreference, Ocr, OcrError, OcrErrorKind, OcrLine, OcrOptions,
};

/// Largest encoded page accepted, before anything decodes it.
pub const MAX_PAGE_BYTES: usize = MAX_INPUT_BYTES;
/// Shown when the page slot stays taken.
pub const PAGE_BUSY_MESSAGE: &str =
    "OCR is already processing a page. Wait for it to finish before retrying.";
/// How long a caller waits for the slot, and then for recognition.
const PAGE_WAIT: Duration = Duration::from_secs(90);
/// How long one [`PageOcr::available`] call waits. A first Vision request can compile models for
/// tens of seconds on a cold cache, so the bound sits above that.
const PROBE_WAIT: Duration = Duration::from_secs(90);

/// Parent-side lifecycle sink for isolated runs, fed `event=… pid=… stage=…`. It never carries
/// paths, environment values or recognized text.
pub type PageLog = Arc<dyn Fn(&str) + Send + Sync>;

/// `Ok` is a completed verdict that may be cached; `Err` is transient and is retried.
type ProbeResult = Result<bool, String>;
type ProbeSlot = Mutex<Option<Arc<watch::Sender<Option<ProbeResult>>>>>;

/// The process-wide page recognizer. Cloning shares the slot, the probe and the health verdict.
#[derive(Clone)]
pub struct PageOcr {
    state: Arc<State>,
}

struct State {
    worker_arg: Option<String>,
    log: Option<PageLog>,
    slot: Arc<Semaphore>,
    healthy: AtomicBool,
    probe: ProbeSlot,
    page_wait: Duration,
    probe_wait: Duration,
}

impl PageOcr {
    /// Recognize in this process.
    pub fn in_process() -> Self {
        Self::build(None, None, PAGE_WAIT, PROBE_WAIT)
    }

    /// Recognize each page in a child of the current executable, selected by `worker_arg`.
    pub fn isolated(worker_arg: impl Into<String>, log: Option<PageLog>) -> Self {
        Self::build(Some(worker_arg.into()), log, PAGE_WAIT, PROBE_WAIT)
    }

    fn build(
        worker_arg: Option<String>,
        log: Option<PageLog>,
        page_wait: Duration,
        probe_wait: Duration,
    ) -> Self {
        PageOcr {
            state: Arc::new(State {
                worker_arg,
                log,
                slot: Arc::new(Semaphore::new(1)),
                healthy: AtomicBool::new(false),
                probe: Mutex::new(None),
                page_wait,
                probe_wait,
            }),
        }
    }

    /// Recognize one encoded page image (PNG or JPEG). Backend-unavailable errors keep their
    /// prefixes byte for byte; other failures are prefixed `OCR recognition failed: `.
    pub async fn recognize(&self, bytes: &[u8]) -> Result<Vec<OcrLine>, String> {
        check_page_size(bytes.len())?;
        let bytes = bytes.to_vec();
        // Wait for the slot instead of refusing: the probe holds it for the first seconds after a
        // page comes into view, which is when a user asks to recognize it.
        let permit = match tokio::time::timeout(
            self.state.page_wait,
            self.state.slot.clone().acquire_owned(),
        )
        .await
        {
            Ok(Ok(permit)) => permit,
            Ok(Err(_)) | Err(_) => return Err(PAGE_BUSY_MESSAGE.to_string()),
        };
        let state = self.state.clone();
        // The permit is released only when the native call actually returns.
        let worker = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            state.recognize_blocking(&bytes).map_err(page_error)
        });
        match tokio::time::timeout(self.state.page_wait, worker).await {
            Ok(Ok(result)) => result,
            Ok(Err(error)) => Err(format!("OCR recognition worker failed: {error}")),
            Err(_) => Err(format!(
                "OCR recognition exceeded the {}s wait limit. Native recognition may still be running; wait before retrying.",
                self.state.page_wait.as_secs()
            )),
        }
    }

    /// Whether this machine has a usable native backend. `Ok(false)` is a stable verdict; `Err`
    /// is a timeout or a probe that failed, and the next call may try again. All callers share
    /// one probe, and a completed verdict answers later calls.
    pub async fn available(&self) -> Result<bool, String> {
        if self.state.healthy.load(Ordering::Acquire) {
            return Ok(true);
        }
        let state = self.state.clone();
        bounded_probe(&self.state.probe, self.state.probe_wait, move || {
            state.probe_blocking()
        })
        .await
    }
}

impl State {
    fn recognize_blocking(&self, bytes: &[u8]) -> Result<Vec<OcrLine>, String> {
        let Some(arg) = self.worker_arg.as_deref() else {
            return native_ocr()
                .recognize_encoded(bytes)
                .map(|result| result.lines)
                .map_err(|error| match error {
                    OcrError::Runtime(message) | OcrError::BackendUnavailable(message) => message,
                    other => other.to_string(),
                });
        };
        let lines = isolated_page(bytes, |request, deadline| {
            self.run_child(arg, request, deadline)
        })?;
        self.healthy.store(true, Ordering::Release);
        Ok(lines)
    }

    fn probe_blocking(&self) -> ProbeResult {
        let Some(arg) = self.worker_arg.as_deref() else {
            return native_ocr().probe_native();
        };
        if self.healthy.load(Ordering::Acquire) {
            return Ok(true);
        }
        let _permit = self
            .slot
            .try_acquire()
            .map_err(|_| PAGE_BUSY_MESSAGE.to_string())?;
        let verdict = isolated_probe(|request, deadline| self.run_child(arg, request, deadline));
        if verdict == Ok(true) {
            self.healthy.store(true, Ordering::Release);
        }
        verdict
    }

    fn run_child(
        &self,
        arg: &str,
        bytes: &[u8],
        deadline: Duration,
    ) -> Result<Vec<OcrLine>, String> {
        let command = WorkerCommand::current_exe(arg)?.with_deadline(deadline);
        let log = |event: &str, pid: Option<u32>, stage: &str| {
            if let Some(log) = &self.log {
                let pid = pid.map_or_else(|| "none".to_string(), |value| value.to_string());
                log(&format!("event={event} pid={pid} stage={stage}"));
            }
        };
        let observer = |event: WorkerEvent| {
            if let WorkerEvent::Spawned { pid } = event {
                log("start", Some(pid), "spawn");
            }
        };
        match command.run_observed(bytes, &observer) {
            Ok(run) => {
                log("success", run.record.pid, "response");
                Ok(run.lines)
            }
            Err(failure) => {
                // A run that never spawned logs nothing.
                if failure.record.pid.is_some() {
                    let (event, stage) = if failure.record.timed_out {
                        if failure.record.exit_code == Some(SELF_DEADLINE_EXIT) {
                            ("timeout", "self-deadline")
                        } else {
                            ("timeout", "wait")
                        }
                    } else if failure.kind == OcrErrorKind::WorkerOutputExceeded {
                        ("failure", "output")
                    } else {
                        ("failure", "response")
                    };
                    log(event, failure.record.pid, stage);
                }
                Err(failure.message)
            }
        }
    }
}

fn native_ocr() -> Ocr {
    Ocr::new(OcrOptions::new(BackendPreference::Native))
}

fn check_page_size(len: usize) -> Result<(), String> {
    if len > MAX_PAGE_BYTES {
        return Err(format!(
            "OCR page image exceeds the 32 MiB limit ({len} bytes)"
        ));
    }
    Ok(())
}

fn page_error(error: String) -> String {
    // The backend prefixes are machine-keyable UI state.
    if is_backend_unavailable(&error) {
        error
    } else {
        format!("OCR recognition failed: {error}")
    }
}

/// One page through fresh children. An empty result is trusted only after a second child reads
/// the known-text canary, and both share one deadline.
fn isolated_page(
    bytes: &[u8],
    run: impl Fn(&[u8], Duration) -> Result<Vec<OcrLine>, String>,
) -> Result<Vec<OcrLine>, String> {
    let budget = crate::worker::WORKER_DEADLINE;
    let started = Instant::now();
    let lines = run(bytes, budget)?;
    if !lines.is_empty() {
        return Ok(lines);
    }
    let remaining = budget.saturating_sub(started.elapsed());
    if remaining.is_zero() {
        return Err("OCR worker exceeded its deadline before canary health check".to_string());
    }
    match run(crate::canary_png(), remaining) {
        Ok(canary) if !canary.is_empty() => Ok(lines),
        Ok(_) => Err(
            "Vision returned no observations and its isolated canary returned no observations"
                .to_string(),
        ),
        Err(error) if is_backend_unavailable(&error) => Err(error),
        Err(error) => Err(format!("Vision canary worker failed: {error}")),
    }
}

fn isolated_probe(run: impl Fn(&[u8], Duration) -> Result<Vec<OcrLine>, String>) -> ProbeResult {
    match run(crate::canary_png(), crate::worker::WORKER_DEADLINE) {
        Ok(lines) if !lines.is_empty() => Ok(true),
        Ok(_) => Err("Vision canary returned no observations".to_string()),
        Err(error) if is_backend_unavailable(&error) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Joins the one probe in `slot`, starting it when there is none, and waits at most `wait`. A
/// caller that times out leaves the probe running for the next caller. Only a finished probe that
/// failed is cleared, so no second worker starts beside a running one.
async fn bounded_probe(
    slot: &ProbeSlot,
    wait: Duration,
    probe: impl FnOnce() -> ProbeResult + Send + 'static,
) -> ProbeResult {
    let tx = {
        let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
        match guard.as_ref() {
            Some(tx) => tx.clone(),
            None => {
                let (tx, _rx) = watch::channel(None);
                let tx = Arc::new(tx);
                *guard = Some(tx.clone());
                let worker_tx = tx.clone();
                tokio::task::spawn_blocking(move || {
                    // A panicking backend must still resolve the channel.
                    let verdict = std::panic::catch_unwind(std::panic::AssertUnwindSafe(probe))
                        .unwrap_or_else(|_| Err("OCR availability probe panicked".to_string()));
                    // `send_replace`: the verdict persists even when every caller has gone.
                    worker_tx.send_replace(Some(verdict));
                });
                tx
            }
        }
    };
    let mut rx = tx.subscribe();
    let observed = match tokio::time::timeout(wait, rx.wait_for(|v| v.is_some())).await {
        Ok(Ok(value)) => value
            .clone()
            .unwrap_or_else(|| Err("OCR availability is unknown".to_string())),
        Ok(Err(_)) => Err("OCR availability probe ended without a result".to_string()),
        Err(_) => {
            return Err(format!(
                "OCR availability probe exceeded the {}s bound",
                wait.as_secs()
            ))
        }
    };
    match observed {
        Ok(value) => Ok(value),
        Err(error) => {
            let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
            if guard.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &tx)) {
                *guard = None;
            }
            Err(format!("OCR availability probe failed: {error}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{OcrRect, MACOS_VISION_UNAVAILABLE};
    use std::cell::RefCell;
    use std::collections::VecDeque;

    fn line() -> OcrLine {
        OcrLine {
            text: "a".to_string(),
            rect: OcrRect {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            confidence: None,
        }
    }

    /// Runs the page policy over scripted child results and returns each child's deadline.
    fn page(
        results: Vec<Result<Vec<OcrLine>, String>>,
    ) -> (Result<Vec<OcrLine>, String>, Vec<Duration>) {
        let queue = RefCell::new(VecDeque::from(results));
        let seen = RefCell::new(Vec::new());
        let out = isolated_page(b"page", |_, deadline| {
            seen.borrow_mut().push(deadline);
            queue
                .borrow_mut()
                .pop_front()
                .expect("unexpected extra run")
        });
        (out, seen.into_inner())
    }

    #[test]
    fn text_needs_no_canary_and_a_blank_page_needs_one() {
        let (out, runs) = page(vec![Ok(vec![line()])]);
        assert_eq!(out.map(|l| l.len()), Ok(1));
        assert_eq!(runs.len(), 1);
        let (out, runs) = page(vec![Ok(vec![]), Ok(vec![line()])]);
        assert_eq!(out.map(|l| l.len()), Ok(0));
        assert_eq!(runs.len(), 2);
        assert!(runs[1] <= runs[0], "the canary gets what the page left");
    }

    #[test]
    fn a_blank_page_is_refused_when_the_canary_fails() {
        let (out, _) = page(vec![Ok(vec![]), Ok(vec![])]);
        assert!(out.unwrap_err().contains("canary returned no observations"));
        let (out, _) = page(vec![Ok(vec![]), Err("boom".to_string())]);
        assert_eq!(out.unwrap_err(), "Vision canary worker failed: boom");
        let unavailable = format!("{MACOS_VISION_UNAVAILABLE} no");
        let (out, _) = page(vec![Ok(vec![]), Err(unavailable.clone())]);
        assert_eq!(out.unwrap_err(), unavailable);
    }

    #[test]
    fn probe_verdicts() {
        assert_eq!(isolated_probe(|_, _| Ok(vec![line()])), Ok(true));
        assert!(isolated_probe(|_, _| Ok(vec![])).is_err());
        assert_eq!(
            isolated_probe(|_, _| Err(format!("{MACOS_VISION_UNAVAILABLE} no"))),
            Ok(false)
        );
        assert_eq!(
            isolated_probe(|_, _| Err("boom".to_string())),
            Err("boom".to_string())
        );
    }

    #[test]
    fn size_limit_and_error_prefixes() {
        assert!(check_page_size(MAX_PAGE_BYTES).is_ok());
        assert!(check_page_size(MAX_PAGE_BYTES + 1)
            .unwrap_err()
            .contains("32 MiB"));
        assert_eq!(page_error("bad".to_string()), "OCR recognition failed: bad");
        let unavailable = format!("{MACOS_VISION_UNAVAILABLE} no");
        assert_eq!(page_error(unavailable.clone()), unavailable);
    }

    #[tokio::test]
    async fn a_taken_slot_reports_busy() {
        let ocr = PageOcr::build(None, None, Duration::from_millis(20), PROBE_WAIT);
        let _held = ocr.state.slot.clone().acquire_owned().await.expect("slot");
        assert_eq!(ocr.recognize(b"page").await.unwrap_err(), PAGE_BUSY_MESSAGE);
    }

    #[tokio::test]
    async fn a_failed_probe_is_retried_and_a_verdict_is_kept() {
        let slot: ProbeSlot = Mutex::new(None);
        let wait = Duration::from_secs(5);
        let failed = bounded_probe(&slot, wait, || Err("x".to_string())).await;
        assert_eq!(failed, Err("OCR availability probe failed: x".to_string()));
        assert_eq!(bounded_probe(&slot, wait, || Ok(false)).await, Ok(false));
        assert_eq!(bounded_probe(&slot, wait, || Ok(true)).await, Ok(false));
    }

    #[tokio::test]
    async fn a_slow_probe_times_out_and_is_joined_later() {
        let slot: ProbeSlot = Mutex::new(None);
        let (release, held) = std::sync::mpsc::channel::<()>();
        let slow = bounded_probe(&slot, Duration::from_millis(20), move || {
            let released = held.recv().is_ok();
            Ok(released)
        })
        .await;
        assert!(slow.unwrap_err().contains("exceeded"));
        release.send(()).expect("probe still waiting");
        let joined = bounded_probe(&slot, Duration::from_secs(5), || Ok(false)).await;
        assert_eq!(joined, Ok(true));
    }

    #[tokio::test]
    async fn a_panicking_probe_resolves() {
        let slot: ProbeSlot = Mutex::new(None);
        let out = bounded_probe(&slot, Duration::from_secs(5), || panic!("probe")).await;
        assert!(out.unwrap_err().contains("panicked"));
    }
}
