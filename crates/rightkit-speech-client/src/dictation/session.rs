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

pub trait Recorder: Send {
    fn start(&mut self) -> Result<(), VoiceCode>;
    fn stop(&mut self) -> Result<Captured, VoiceCode>;
    fn cancel(&mut self);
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

enum State {
    Idle,
    Recording(Box<dyn Recorder>),
    Transcribing { token: CancelToken },
}

struct Inner {
    state: State,
    retained: Vec<Retained>,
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
        self.lock()
            .retained
            .iter()
            .map(|r| r.path.clone())
            .collect()
    }

    pub fn start(&self) -> Result<(), VoiceFailure> {
        match self.availability() {
            Availability::Ready => {}
            Availability::Hidden | Availability::NeedsHost => {
                return Err(VoiceCode::NoHost.into());
            }
        }
        self.reap_retained();
        let mut inner = self.lock();
        if !matches!(inner.state, State::Idle) {
            return Err(VoiceCode::MicBusy.into());
        }
        let mut recorder = (self.new_recorder)();
        self.events.emit(&VoiceEvent::SessionStart);
        if let Err(code) = recorder.start() {
            self.events.emit(&VoiceEvent::Failed { code });
            self.events.emit(&VoiceEvent::SessionEnd);
            return Err(code.into());
        }
        self.events.emit(&VoiceEvent::MicOpened);
        inner.state = State::Recording(recorder);
        Ok(())
    }

    pub fn stop(
        &self,
        progress: impl FnMut(Phase) + Send + 'static,
    ) -> Result<String, VoiceFailure> {
        let mut recorder = {
            let mut inner = self.lock();
            match std::mem::replace(&mut inner.state, State::Idle) {
                State::Recording(recorder) => recorder,
                other => {
                    inner.state = other;
                    return Err(VoiceCode::MicFailed.into());
                }
            }
        };
        let captured = recorder.stop();
        self.events.emit(&VoiceEvent::MicClosed);
        let captured = match captured {
            Ok(c) => c,
            Err(code) => return Err(self.fail(code)),
        };
        if captured.duration_ms() < MIN_RECORDING_MS {
            self.events.emit(&VoiceEvent::SessionEnd);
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
            return Err(self.fail(VoiceCode::NoHost));
        };
        let Ok(request_id) = new_request_id(&self.request_prefix) else {
            return Err(self.fail(VoiceCode::MicFailed));
        };
        let path = match self
            .folder
            .write_wav(&request_id, &captured.samples, captured.sample_rate)
        {
            Ok(path) => path,
            Err(_) => return Err(self.fail(VoiceCode::MicFailed)),
        };
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        self.events.emit(&VoiceEvent::TranscriptionRequested {
            request_id: request_id.clone(),
            size,
            duration_ms: captured.duration_ms(),
        });

        let token = CancelToken::new();
        self.lock().state = State::Transcribing {
            token: token.clone(),
        };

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

        let result = transcribe_via_service_policy(
            &root,
            CLIENT_ROLE,
            &path,
            &mut opts,
            Launch::Never,
            &NeverLaunch,
        );
        self.lock().state = State::Idle;

        match result {
            Ok(done) => {
                self.folder.remove(&path);
                self.events.emit(&VoiceEvent::Completed {
                    ms: started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
                });
                self.events.emit(&VoiceEvent::SessionEnd);
                Ok(done.transcript.text)
            }
            Err(error) => {
                let code = VoiceCode::from_client(&error);
                if code == VoiceCode::Cancelled {
                    self.after_cancel(&root, &token, request_id, path);
                } else {
                    self.folder.remove(&path);
                }
                Err(self.fail(code))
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

    pub fn cancel(&self) {
        let mut inner = self.lock();
        match std::mem::replace(&mut inner.state, State::Idle) {
            State::Recording(mut recorder) => {
                recorder.cancel();
                drop(inner);
                self.events.emit(&VoiceEvent::MicClosed);
                self.events.emit(&VoiceEvent::SessionEnd);
            }
            State::Transcribing { token } => {
                token.cancel();
                inner.state = State::Transcribing { token };
            }
            State::Idle => {}
        }
    }

    fn fail(&self, code: VoiceCode) -> VoiceFailure {
        self.events.emit(&VoiceEvent::Failed { code });
        self.events.emit(&VoiceEvent::SessionEnd);
        code.into()
    }
}

pub fn new_request_id(prefix: &str) -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)?;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("{prefix}{hex}"))
}
