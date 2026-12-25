use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::{
    cancel_request, connect, transcribe_via_service_policy, CancelOutcome, CancelToken,
    ClientError, JobStatus, Launch, Progress, TranscribeOptions,
};

use super::code::{VoiceCode, VoiceFailure};
use super::events::{VoiceEvent, VoiceEvents};
use super::host::{availability, Availability, NeverLaunch, CLIENT_ROLE};
use super::recording::{RecordingFolder, SWEEP_AGE};

pub const MIN_RECORDING_MS: u64 = 300;

pub const CANCEL_BOUND: Duration = Duration::from_secs(2);

pub const STALL_TIMEOUT: Duration = Duration::from_secs(120);

pub const DEFAULT_REQUEST_PREFIX: &str = "voice-";

#[derive(Debug, Clone, PartialEq)]
pub struct Captured {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

impl Captured {
    pub fn duration_ms(&self) -> u64 {
        if self.sample_rate == 0 {
            return 0;
        }
        self.samples.len() as u64 * 1000 / u64::from(self.sample_rate)
    }
}

/// The microphone of one recording. Dropping it closes the microphone.
pub trait Recorder: Send {
    fn start(&mut self) -> Result<(), VoiceCode>;
    fn stop(&mut self) -> Result<Captured, VoiceCode>;
    fn cancel(&mut self);
    /// Why the recording [`Recorder::stop`] returned ends before the speaker did.
    fn cut_short(&self) -> Option<VoiceCode> {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum Phase {
    Transcribing,
    Queued { position: u32, reason: String },
}

struct Retained {
    request_id: String,
    path: PathBuf,
}

/// Only `Idle` admits a new session.
enum State {
    Idle,
    /// The microphone is opening for `owner`; `cancelled` once the recording is not wanted.
    Opening {
        owner: Option<String>,
        cancelled: bool,
    },
    Recording {
        recorder: Box<dyn Recorder>,
        owner: Option<String>,
    },
    /// The recording is being drained and saved; `cancelled` keeps it from the host.
    Stopping {
        cancelled: bool,
    },
    Transcribing {
        token: CancelToken,
    },
}

struct Inner {
    state: State,
    retained: Vec<Retained>,
    /// Recordings the host could not take, newest last, each with its length. [`Dictation::retry`] sends them again.
    failed: Vec<(PathBuf, u64)>,
}

/// Frees a session whose thread panicked while its microphone was opening or stopping.
struct Unwind<'a>(&'a Dictation);

impl Drop for Unwind<'_> {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        let mut inner = self.0.lock();
        if matches!(inner.state, State::Opening { .. } | State::Stopping { .. }) {
            inner.state = State::Idle;
        }
    }
}

pub struct Dictation {
    os_has_host: bool,
    root: Option<PathBuf>,
    folder: RecordingFolder,
    request_prefix: String,
    events: Arc<dyn VoiceEvents>,
    new_recorder: Box<dyn Fn() -> Box<dyn Recorder> + Send + Sync>,
    inner: Mutex<Inner>,
}

impl Dictation {
    pub fn new(
        os_has_host: bool,
        root: Option<PathBuf>,
        folder: RecordingFolder,
        events: Arc<dyn VoiceEvents>,
        new_recorder: Box<dyn Fn() -> Box<dyn Recorder> + Send + Sync>,
    ) -> Self {
        Self {
            os_has_host,
            root,
            folder,
            request_prefix: DEFAULT_REQUEST_PREFIX.to_string(),
            events,
            new_recorder,
            inner: Mutex::new(Inner {
                state: State::Idle,
                retained: Vec::new(),
                failed: Vec::new(),
            }),
        }
    }

    /// The dictation of this computer: its speech host, the recording folder `folder_name` and a
    /// microphone recorder on threads named `capture_thread`. `None` when the folder is unusable.
    pub fn system(
        folder_name: &str,
        capture_thread: &'static str,
        request_prefix: &str,
        events: Arc<dyn VoiceEvents>,
    ) -> Option<Arc<Self>> {
        let folder = RecordingFolder::system(folder_name).ok()?;
        Some(Arc::new(
            Self::new(
                super::host::os_has_speech_host(),
                super::host::suite_root(),
                folder,
                events,
                Box::new(move || Box::new(super::capture::CpalRecorder::new(capture_thread))),
            )
            .with_request_prefix(request_prefix),
        ))
    }

    /// The dictation a host command acts on.
    ///
    /// # Errors
    ///
    /// `Unsupported` when the host has none.
    pub fn held(dictation: Option<&Arc<Self>>) -> Result<Arc<Self>, VoiceFailure> {
        dictation
            .cloned()
            .ok_or_else(|| VoiceCode::Unsupported.into())
    }

    /// [`Self::availability`], or `Hidden` when there is no dictation.
    pub fn availability_of(dictation: Option<&Self>) -> Availability {
        dictation.map_or(Availability::Hidden, Self::availability)
    }

    pub fn with_request_prefix(mut self, request_prefix: impl Into<String>) -> Self {
        self.request_prefix = request_prefix.into();
        self
    }

    pub fn availability(&self) -> Availability {
        availability(self.os_has_host, self.root.as_deref())
    }

    pub fn folder(&self) -> &RecordingFolder {
        &self.folder
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn sweep_at_launch(&self) -> usize {
        let owned = self.owned_paths();
        self.folder.sweep(SWEEP_AGE, &owned)
    }

    fn owned_paths(&self) -> HashSet<PathBuf> {
        let inner = self.lock();
        let retained = inner.retained.iter().map(|r| r.path.clone());
        let failed = inner.failed.iter().map(|(path, _)| path.clone());
        retained.chain(failed).collect()
    }

    pub fn start(&self) -> Result<(), VoiceFailure> {
        self.ready()?;
        self.open(None)
    }

    /// [`Self::start`] for the window `owner`, so that [`Self::release`] can close its microphone.
    pub fn start_for(&self, owner: &str) -> Result<(), VoiceFailure> {
        self.ready()?;
        self.open(Some(owner.to_string()))
    }

    fn ready(&self) -> Result<(), VoiceFailure> {
        match self.availability() {
            Availability::Ready => Ok(()),
            Availability::Hidden | Availability::NeedsHost => Err(VoiceCode::NoHost.into()),
        }
    }

    /// Claims the session before the slow work and holds no lock during it, so that a cancel or a
    /// closed window is heard while the microphone opens.
    fn open(&self, owner: Option<String>) -> Result<(), VoiceFailure> {
        {
            let mut inner = self.lock();
            if !matches!(inner.state, State::Idle) {
                return Err(VoiceCode::MicBusy.into());
            }
            inner.state = State::Opening {
                owner,
                cancelled: false,
            };
        }
        let _unwind = Unwind(self);
        self.reap_retained();
        let mut recorder = (self.new_recorder)();
        self.events.emit(&VoiceEvent::SessionStart);
        let opened = recorder.start();
        let mut inner = self.lock();
        let (owner, cancelled) = match std::mem::replace(&mut inner.state, State::Idle) {
            State::Opening { owner, cancelled } => (owner, cancelled),
            other => {
                inner.state = other;
                (None, true)
            }
        };
        if let Err(code) = opened {
            return Err(self.fail(inner, code));
        }
        self.events.emit(&VoiceEvent::MicOpened);
        if cancelled {
            recorder.cancel();
            self.end(inner, &[VoiceEvent::MicClosed, VoiceEvent::SessionEnd]);
            return Err(VoiceCode::Cancelled.into());
        }
        inner.state = State::Recording { recorder, owner };
        Ok(())
    }

    /// Ends the recording and returns its text. While the microphone is still opening, the stop is
    /// remembered: the start closes the microphone unread and both are `Cancelled`.
    pub fn stop(
        &self,
        progress: impl FnMut(Phase) + Send + 'static,
    ) -> Result<String, VoiceFailure> {
        let mut recorder = {
            let mut inner = self.lock();
            match std::mem::replace(&mut inner.state, State::Stopping { cancelled: false }) {
                State::Recording { recorder, .. } => recorder,
                State::Opening { owner, .. } => {
                    inner.state = State::Opening {
                        owner,
                        cancelled: true,
                    };
                    return Err(VoiceCode::Cancelled.into());
                }
                other => {
                    inner.state = other;
                    return Err(VoiceCode::MicFailed.into());
                }
            }
        };
        let _unwind = Unwind(self);
        let captured = recorder.stop();
        self.events.emit(&VoiceEvent::MicClosed);
        let captured = match captured {
            Ok(c) => c,
            Err(code) => return Err(self.abandon(code)),
        };
        if let Some(code) = recorder.cut_short() {
            self.events.emit(&VoiceEvent::CutShort { code });
        }
        if captured.duration_ms() < MIN_RECORDING_MS {
            self.end(self.lock(), &[VoiceEvent::SessionEnd]);
            return Err(VoiceCode::Cancelled.into());
        }
        self.transcribe(captured, progress)
    }

    fn transcribe(
        &self,
        captured: Captured,
        progress: impl FnMut(Phase) + Send + 'static,
    ) -> Result<String, VoiceFailure> {
        let Some(root) = self.root.clone() else {
            return Err(self.abandon(VoiceCode::NoHost));
        };
        let Ok(request_id) = new_request_id(&self.request_prefix) else {
            return Err(self.abandon(VoiceCode::MicFailed));
        };
        let path = match self
            .folder
            .write_wav(&request_id, &captured.samples, captured.sample_rate)
        {
            Ok(path) => path,
            Err(_) => return Err(self.abandon(VoiceCode::MicFailed)),
        };
        let token = CancelToken::new();
        {
            let mut inner = self.lock();
            if matches!(inner.state, State::Stopping { cancelled: true }) {
                self.folder.remove(&path);
                self.end(inner, &[VoiceEvent::SessionEnd]);
                return Err(VoiceCode::Cancelled.into());
            }
            inner.state = State::Transcribing {
                token: token.clone(),
            };
        }
        let duration_ms = captured.duration_ms();
        self.submit(&root, request_id, path, duration_ms, token, progress)
    }

    /// Sends the newest recording the host could not take again. `Cancelled` when there is none.
    pub fn retry(
        &self,
        progress: impl FnMut(Phase) + Send + 'static,
    ) -> Result<String, VoiceFailure> {
        let Some(root) = self.root.clone() else {
            return Err(VoiceCode::NoHost.into());
        };
        let request_id = new_request_id(&self.request_prefix).map_err(|_| VoiceCode::MicFailed)?;
        let token = CancelToken::new();
        let (path, duration_ms) = {
            let mut inner = self.lock();
            if !matches!(inner.state, State::Idle) {
                return Err(VoiceCode::MicBusy.into());
            }
            let Some(recording) = inner.failed.pop() else {
                return Err(VoiceCode::Cancelled.into());
            };
            inner.state = State::Transcribing {
                token: token.clone(),
            };
            recording
        };
        self.submit(&root, request_id, path, duration_ms, token, progress)
    }

    /// Hands a written recording to the host; the state is already `Transcribing` under `token`.
    fn submit(
        &self,
        root: &Path,
        request_id: String,
        path: PathBuf,
        duration_ms: u64,
        token: CancelToken,
        progress: impl FnMut(Phase) + Send + 'static,
    ) -> Result<String, VoiceFailure> {
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        self.events.emit(&VoiceEvent::TranscriptionRequested {
            request_id: request_id.clone(),
            size,
            duration_ms,
        });

        let started = Instant::now();
        let events = self.events.clone();
        let mut report = progress;
        let mut opts = TranscribeOptions::new(STALL_TIMEOUT)
            .request_id(request_id.clone())
            .cancel_token(token.clone())
            .on_progress(move |p| match p {
                Progress::Queued {
                    position, reason, ..
                } => {
                    let reason = reason.as_str().to_string();
                    events.emit(&VoiceEvent::Queued {
                        position: *position,
                        reason: reason.clone(),
                    });
                    report(Phase::Queued {
                        position: *position,
                        reason,
                    });
                }
                Progress::Submitted | Progress::Running { .. } => report(Phase::Transcribing),
                _ => {}
            });

        let answer = transcribe_via_service_policy(
            root,
            CLIENT_ROLE,
            &path,
            &mut opts,
            Launch::Never,
            &NeverLaunch,
        )
        .map(|done| done.transcript.text)
        .map_err(|error| VoiceCode::from_client(&error));
        let recording = Retained { request_id, path };
        self.settle(root, recording, duration_ms, &token, started, answer)
    }

    /// Ends a transcription with the host's `answer`. A cancel made before the session is freed
    /// wins over it: no text is delivered.
    fn settle(
        &self,
        root: &Path,
        recording: Retained,
        duration_ms: u64,
        token: &CancelToken,
        started: Instant,
        answer: Result<String, VoiceCode>,
    ) -> Result<String, VoiceFailure> {
        let Retained { request_id, path } = recording;
        // `cancel` fires the token under this lock, so it is seen here or it came too late.
        let mut inner = self.lock();
        let answer = if token.is_cancelled() {
            Err(VoiceCode::Cancelled)
        } else {
            answer
        };
        match answer {
            Ok(text) => {
                self.folder.remove(&path);
                let ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
                self.end(
                    inner,
                    &[VoiceEvent::Completed { ms }, VoiceEvent::SessionEnd],
                );
                Ok(text)
            }
            Err(VoiceCode::Cancelled) => {
                let failure = self.fail(inner, VoiceCode::Cancelled);
                self.after_cancel(root, token, request_id, path);
                Err(failure)
            }
            Err(code) => {
                if can_retry(code) {
                    inner.failed.push((path, duration_ms));
                } else {
                    self.folder.remove(&path);
                }
                Err(self.fail(inner, code))
            }
        }
    }

    fn after_cancel(&self, root: &Path, token: &CancelToken, request_id: String, path: PathBuf) {
        match cancel_request(root, token, &request_id, CANCEL_BOUND) {
            CancelOutcome::Finished(_) | CancelOutcome::NoLongerActive => self.folder.remove(&path),
            CancelOutcome::StillActive(_) | CancelOutcome::Unknown(_) => {
                self.lock().retained.push(Retained { request_id, path });
            }
        }
    }

    pub fn reap_retained(&self) {
        let pending: Vec<Retained> = std::mem::take(&mut self.lock().retained);
        let mut keep = Vec::new();
        for item in pending {
            let status = self.root.as_deref().map(|root| {
                connect(root).and_then(|mut client| client.job_status(&item.request_id))
            });
            let settled = match status {
                Some(Ok(JobStatus::Active(_))) => false,
                Some(Ok(_)) => true,
                Some(Err(ClientError::NoService)) | None => true,
                Some(Err(_)) => false,
            };
            if settled {
                self.folder.remove(&item.path);
            } else {
                keep.push(item);
            }
        }
        self.lock().retained.extend(keep);
    }

    /// Ends the session wherever it is: nothing recorded or heard so far is delivered.
    pub fn cancel(&self) {
        let mut inner = self.lock();
        if matches!(inner.state, State::Recording { .. }) {
            return self.discard(inner);
        }
        match &mut inner.state {
            State::Opening { cancelled, .. } | State::Stopping { cancelled } => *cancelled = true,
            State::Transcribing { token } => token.cancel(),
            State::Idle | State::Recording { .. } => {}
        };
    }

    /// The window `owner` is gone: a microphone it holds or is opening is closed and its audio
    /// thrown away. Another window's session is left alone.
    pub fn release(&self, owner: &str) {
        let mut inner = self.lock();
        if matches!(&inner.state, State::Recording { owner: Some(held), .. } if held.as_str() == owner)
        {
            return self.discard(inner);
        }
        if let State::Opening {
            owner: Some(held),
            cancelled,
        } = &mut inner.state
        {
            if held.as_str() == owner {
                *cancelled = true;
            }
        };
    }

    /// Closes the recording in `inner` and throws it away.
    fn discard(&self, mut inner: MutexGuard<'_, Inner>) {
        match std::mem::replace(&mut inner.state, State::Idle) {
            State::Recording { mut recorder, .. } => {
                recorder.cancel();
                self.end(inner, &[VoiceEvent::MicClosed, VoiceEvent::SessionEnd]);
            }
            other => inner.state = other,
        }
    }

    /// [`Self::fail`] for a stop that never reached the host: the session is free again.
    fn abandon(&self, code: VoiceCode) -> VoiceFailure {
        self.fail(self.lock(), code)
    }

    /// Frees the session in `inner` as failed with `code`.
    fn fail(&self, inner: MutexGuard<'_, Inner>, code: VoiceCode) -> VoiceFailure {
        self.end(
            inner,
            &[VoiceEvent::Failed { code }, VoiceEvent::SessionEnd],
        );
        code.into()
    }

    /// Frees the session and sends its `last` events under one lock, so that no event of the next
    /// session comes before them. The event sink must therefore not call back into `Dictation`.
    fn end(&self, mut inner: MutexGuard<'_, Inner>, last: &[VoiceEvent]) {
        inner.state = State::Idle;
        for event in last {
            self.events.emit(event);
        }
    }
}

/// The host could not take the recording; nothing says the recording is at fault.
fn can_retry(code: VoiceCode) -> bool {
    matches!(
        code,
        VoiceCode::NoHost
            | VoiceCode::HostLost
            | VoiceCode::HostUnavailable
            | VoiceCode::LeaseUnavailable
            | VoiceCode::QueueFull
            | VoiceCode::Timeout
    )
}

pub fn new_request_id(prefix: &str) -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)?;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("{prefix}{hex}"))
}

#[cfg(test)]
mod tests {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;

    use super::*;

    struct Silent;

    impl VoiceEvents for Silent {
        fn emit(&self, _: &VoiceEvent) {}
    }

    #[test]
    fn a_recording_no_host_took_is_kept_and_can_be_sent_again() {
        let temp = tempfile::tempdir().unwrap();
        let folder = RecordingFolder::under(temp.path(), "recordings").unwrap();
        let recordings = folder.dir().to_path_buf();
        let dictation = Dictation::new(
            true,
            Some(temp.path().join("no-host")),
            folder,
            Arc::new(Silent),
            Box::new(|| unreachable!("nothing is recorded")),
        );
        let kept = || std::fs::read_dir(&recordings).unwrap().count();
        let captured = Captured {
            samples: vec![0.0; 16_000],
            sample_rate: 16_000,
        };
        let failed = dictation.transcribe(captured, |_| {}).unwrap_err();
        assert_eq!(failed.code, VoiceCode::NoHost);
        assert_eq!(kept(), 1);
        assert_eq!(dictation.retry(|_| {}).unwrap_err().code, VoiceCode::NoHost);
        assert_eq!(kept(), 1);
    }

    /// Waits inside the call named `holds` until the test lets it go, or panics inside the call
    /// named `panic <call>`.
    #[derive(Clone)]
    struct Hold {
        holds: &'static str,
        entered: mpsc::Sender<()>,
        go: Arc<Mutex<mpsc::Receiver<()>>>,
    }

    impl Hold {
        fn pause(&self, call: &str) {
            if self.holds.strip_prefix("panic ") == Some(call) {
                panic!("broke in {call}");
            }
            if self.holds == call {
                self.entered.send(()).unwrap();
                self.go.lock().unwrap().recv().unwrap();
            }
        }
    }

    impl VoiceEvents for Hold {
        fn emit(&self, event: &VoiceEvent) {
            if *event == VoiceEvent::SessionEnd {
                self.pause("session end");
            }
        }
    }

    struct Mic {
        hold: Hold,
        closed_unread: Arc<AtomicBool>,
    }

    impl Recorder for Mic {
        fn start(&mut self) -> Result<(), VoiceCode> {
            self.hold.pause("start");
            Ok(())
        }
        fn stop(&mut self) -> Result<Captured, VoiceCode> {
            self.hold.pause("stop");
            Ok(Captured {
                samples: vec![0.0; 16_000],
                sample_rate: 16_000,
            })
        }
        fn cancel(&mut self) {
            self.closed_unread.store(true, Ordering::SeqCst);
        }
    }

    struct Rig {
        dictation: Dictation,
        entered: mpsc::Receiver<()>,
        go: mpsc::Sender<()>,
        closed_unread: Arc<AtomicBool>,
        recordings: PathBuf,
        _temp: tempfile::TempDir,
    }

    fn rig(holds: &'static str) -> Rig {
        let temp = tempfile::tempdir().unwrap();
        let folder = RecordingFolder::under(temp.path(), "recordings").unwrap();
        let recordings = folder.dir().to_path_buf();
        let (entered_tx, entered) = mpsc::channel();
        let (go, go_rx) = mpsc::channel();
        let go_rx = Arc::new(Mutex::new(go_rx));
        let closed_unread = Arc::new(AtomicBool::new(false));
        let closed = closed_unread.clone();
        let hold = Hold {
            holds,
            entered: entered_tx,
            go: go_rx,
        };
        let dictation = Dictation::new(
            true,
            Some(temp.path().join("no-host")),
            folder,
            Arc::new(hold.clone()),
            Box::new(move || {
                Box::new(Mic {
                    hold: hold.clone(),
                    closed_unread: closed.clone(),
                })
            }),
        );
        Rig {
            dictation,
            entered,
            go,
            closed_unread,
            recordings,
            _temp: temp,
        }
    }

    /// Runs `call` on its own thread and `meanwhile` while the microphone holds it.
    fn during<T: Send, M>(
        rig: &Rig,
        call: impl FnOnce(&Dictation) -> T + Send,
        meanwhile: impl FnOnce(&Dictation) -> M,
    ) -> (T, M) {
        let dictation = &rig.dictation;
        std::thread::scope(|scope| {
            let running = scope.spawn(move || call(dictation));
            rig.entered.recv().unwrap();
            let seen = meanwhile(dictation);
            rig.go.send(()).unwrap();
            (running.join().unwrap(), seen)
        })
    }

    #[test]
    fn a_start_during_a_stop_is_refused_until_the_recording_is_saved() {
        let rig = rig("stop");
        rig.dictation.open(None).unwrap();
        let (stopped, second) = during(&rig, |d| d.stop(|_| {}), |d| d.open(None));
        assert_eq!(second.unwrap_err().code, VoiceCode::MicBusy);
        assert_eq!(stopped.unwrap_err().code, VoiceCode::NoHost);
        rig.dictation.open(None).unwrap();
    }

    #[test]
    fn a_cancel_during_a_stop_keeps_the_recording_from_the_host() {
        let rig = rig("stop");
        rig.dictation.open(None).unwrap();
        let (stopped, ()) = during(&rig, |d| d.stop(|_| {}), |d| d.cancel());
        assert_eq!(stopped.unwrap_err().code, VoiceCode::Cancelled);
        assert_eq!(std::fs::read_dir(&rig.recordings).unwrap().count(), 0);
        rig.dictation.open(None).unwrap();
    }

    #[test]
    fn a_cancel_during_a_start_closes_the_microphone() {
        let rig = rig("start");
        let (started, ()) = during(&rig, |d| d.open(None), |d| d.cancel());
        assert_eq!(started.unwrap_err().code, VoiceCode::Cancelled);
        assert!(rig.closed_unread.load(Ordering::SeqCst));
        assert_eq!(
            rig.dictation.stop(|_| {}).unwrap_err().code,
            VoiceCode::MicFailed
        );
    }

    #[test]
    fn a_window_closed_during_its_start_keeps_no_microphone() {
        let rig = rig("start");
        let (started, ()) = during(
            &rig,
            |d| d.open(Some("main".to_string())),
            |d| d.release("main"),
        );
        assert_eq!(started.unwrap_err().code, VoiceCode::Cancelled);
        assert!(rig.closed_unread.load(Ordering::SeqCst));
    }

    #[test]
    fn a_closed_window_releases_only_the_microphone_it_holds() {
        let rig = rig("");
        rig.dictation.open(Some("main".to_string())).unwrap();
        rig.dictation.release("other");
        assert!(!rig.closed_unread.load(Ordering::SeqCst));
        rig.dictation.release("main");
        assert!(rig.closed_unread.load(Ordering::SeqCst));
    }

    #[test]
    fn a_stop_during_a_start_closes_the_microphone_and_is_quiet() {
        let rig = rig("start");
        let (started, stopped) = during(&rig, |d| d.open(None), |d| d.stop(|_| {}));
        assert_eq!(stopped.unwrap_err().code, VoiceCode::Cancelled);
        assert_eq!(started.unwrap_err().code, VoiceCode::Cancelled);
        assert!(rig.closed_unread.load(Ordering::SeqCst));
        assert!(matches!(rig.dictation.lock().state, State::Idle));
    }

    #[test]
    fn a_panic_while_opening_or_stopping_frees_the_session() {
        let opening = rig("panic start");
        let broke = catch_unwind(AssertUnwindSafe(|| opening.dictation.open(None)));
        assert!(broke.is_err());
        assert!(matches!(opening.dictation.lock().state, State::Idle));

        let stopping = rig("panic stop");
        stopping.dictation.open(None).unwrap();
        let broke = catch_unwind(AssertUnwindSafe(|| stopping.dictation.stop(|_| {})));
        assert!(broke.is_err());
        assert!(matches!(stopping.dictation.lock().state, State::Idle));
    }

    #[test]
    fn a_late_cancel_delivers_no_text() {
        let rig = rig("");
        let root = rig.dictation.root.clone().unwrap();
        let path = rig
            .dictation
            .folder
            .write_wav("voice-late", &[0.0; 16], 16_000)
            .unwrap();
        let token = CancelToken::new();
        rig.dictation.lock().state = State::Transcribing {
            token: token.clone(),
        };
        rig.dictation.cancel();
        let recording = Retained {
            request_id: "voice-late".to_string(),
            path,
        };
        let answer = Ok("heard".to_string());
        let settled = rig
            .dictation
            .settle(&root, recording, 1_000, &token, Instant::now(), answer);
        assert_eq!(settled.unwrap_err().code, VoiceCode::Cancelled);
        assert!(rig.dictation.lock().failed.is_empty());
    }

    #[test]
    fn no_session_can_start_until_the_last_one_has_said_it_ended() {
        let ends: [fn(&Dictation); 2] = [
            |d| d.cancel(),
            |d| {
                let _ = d.stop(|_| {});
            },
        ];
        for end in ends {
            let rig = rig("session end");
            rig.dictation.open(None).unwrap();
            let ((), locked) = during(&rig, end, |d| d.inner.try_lock().is_err());
            assert!(locked);
        }
    }
}
